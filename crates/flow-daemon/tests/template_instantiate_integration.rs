#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::{collections::HashSet, num::NonZeroU32, path::Path, sync::Arc};

use async_trait::async_trait;
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{
    AgentProfile, AgentRuntimeConfig, ApiErrorEnvelope, CliProviderDetector,
    CreateAgentProfileRequest, EffortId, EntityVersionSummary, HarnessDetection, HarnessId,
    HarnessRegistry, InstantiateTemplateResponse, InvocationBudgets, LoginState, NodeKind,
    OutputContract, ToolPermissions,
};
use flow_daemon::{
    DaemonConfig, RunningDaemon,
    agent_configs::agent_config_path,
    flow_configs::{flow_config_path, flow_template_config_path},
    start_daemon_with_detector,
};
use flow_harnesses::DefaultHarnessRegistry;
use serde::de::DeserializeOwned;
use tempfile::TempDir;
use tower::ServiceExt;

const MAX_TEST_BODY_BYTES: usize = 8 * 1024 * 1024;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct SelectiveDetector {
    installed_ids: HashSet<HarnessId>,
}

#[async_trait]
impl CliProviderDetector for SelectiveDetector {
    async fn detect(&self) -> Vec<HarnessDetection> {
        DefaultHarnessRegistry::default()
            .descriptors()
            .into_iter()
            .map(|desc| {
                let installed = self.installed_ids.contains(&desc.harness_id);
                HarnessDetection {
                    harness_id: desc.harness_id,
                    installed,
                    version: installed.then(|| "1.0.0-fake".to_owned()),
                    resolved_path: installed
                        .then(|| format!("/fake/bin/{}", desc.binary_name).into()),
                    login: LoginState::Unknown,
                    checked_versions: None,
                    checked_version_notice: None,
                }
            })
            .collect()
    }
}

async fn start_daemon(data_dir: &Path, installed: &[&str]) -> TestResult<RunningDaemon> {
    let installed_ids = installed.iter().map(|id| HarnessId::new(*id)).collect();
    let daemon = start_daemon_with_detector(
        support::accepted(DaemonConfig {
            data_dir: data_dir.to_path_buf(),
            host: "127.0.0.1".to_owned(),
            port: 0,
            static_dir: None,
            allowed_origins: Vec::new(),
            plugin_clone_dir: std::env::temp_dir(),
            git_config_global: support::test_git_config(),
        }),
        Arc::new(SelectiveDetector { installed_ids }),
    )
    .await?;
    Ok(daemon)
}

async fn send_json<T: DeserializeOwned>(
    daemon: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Option<serde_json::Value>,
) -> TestResult<(StatusCode, T)> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, daemon.addr().to_string())
        .header(header::ORIGIN, daemon.origin());
    let request = match body {
        Some(payload) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            builder.body(Body::from(serde_json::to_vec(&payload)?))?
        }
        None => builder.body(Body::empty())?,
    };
    let response = daemon.router().oneshot(request).await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), MAX_TEST_BODY_BYTES).await?;
    let parsed: T = serde_json::from_slice(&bytes).map_err(|err| {
        format!(
            "failed to decode {} response: {err}: {}",
            status,
            String::from_utf8_lossy(&bytes)
        )
    })?;
    Ok((status, parsed))
}

async fn delete_seeded_starters(daemon: &RunningDaemon, ids: &[&str]) -> TestResult {
    for id in ids {
        let req = Request::builder()
            .method(Method::DELETE)
            .uri(format!("/api/agents/{id}"))
            .header(header::HOST, daemon.addr().to_string())
            .header(header::ORIGIN, daemon.origin())
            .body(Body::empty())?;
        let resp = daemon.router().oneshot(req).await?;
        assert!(
            resp.status() == StatusCode::NO_CONTENT || resp.status() == StatusCode::NOT_FOUND,
            "unexpected status {} deleting starter {id}",
            resp.status()
        );
    }
    Ok(())
}

const SMALL_FIX_STARTERS: [&str; 4] = [
    "agt_starter_fix_planner",
    "agt_starter_systems",
    "agt_starter_reviewer",
    "agt_starter_writer",
];

#[tokio::test]
async fn instantiate_reuses_case_insensitive_agents_binds_to_installed_harness_and_records_history()
-> TestResult {
    let tmp = TempDir::new()?;
    let daemon = start_daemon(tmp.path(), &["Codex"]).await?;
    delete_seeded_starters(&daemon, &SMALL_FIX_STARTERS).await?;

    // settings.json points to uninstalled ClaudeCode; instantiation must fall back to installed Codex.
    let (settings_status, _): (_, serde_json::Value) = send_json(
        &daemon,
        Method::PUT,
        "/api/settings",
        Some(serde_json::json!({ "default_orchestrator_harness": "ClaudeCode" })),
    )
    .await?;
    assert_eq!(settings_status, StatusCode::OK);

    // Pre-create a local agent matching "Fix Planner" case-insensitively.
    let create_req = CreateAgentProfileRequest {
        project_id: None,
        name: "fix planner".to_owned(),
        role: "Local Root-Cause Planner".to_owned(),
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: HarnessId::new("Codex"),
            model: "gpt-5.4".to_owned(),
            effort: Some(EffortId::new("high")),
            system_prompt: "Local system".to_owned(),
            main_prompt: "Local main".to_owned(),
            tools: ToolPermissions {
                read: true,
                edit: true,
                shell: true,
                web: false,
                library_item_ids: Vec::new(),
            },
            asset_worker: None,
        },
        output_contract: OutputContract::Text {
            expected_files: vec!["docs/fix-plan.md".to_owned()],
        },
        budgets: InvocationBudgets {
            timeout_secs: NonZeroU32::MIN,
            max_turns: None,
            max_consults: None,
        },
        ui_meta: None,
        loop_guard: None,
    };
    let (agent_status, existing_agent): (_, AgentProfile) = send_json(
        &daemon,
        Method::POST,
        "/api/agents",
        Some(serde_json::to_value(&create_req)?),
    )
    .await?;
    assert_eq!(agent_status, StatusCode::CREATED);

    let tpl_path = flow_template_config_path(tmp.path(), &"tpl_small_fix".into());
    let tpl_before = std::fs::read_to_string(&tpl_path)?;

    let (status, resp): (_, InstantiateTemplateResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flow-graph-templates/tpl_small_fix/instantiate",
        Some(serde_json::json!({ "name": "Login Race Fix" })),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(resp.flow.name, "Login Race Fix");
    assert_ne!(resp.flow.id.as_str(), "tpl_small_fix");
    assert_eq!(
        resp.flow.ui_meta.as_ref().map(|m| m.is_template),
        Some(false)
    );
    assert_eq!(resp.reused_agent_ids, vec![existing_agent.id.clone()]);
    assert_eq!(resp.created_agents.len(), 3);

    for created in &resp.created_agents {
        let AgentRuntimeConfig::CliHarness {
            provider, model, ..
        } = &created.runtime
        else {
            return Err("expected CliHarness runtime".into());
        };
        assert_eq!(provider, &HarnessId::new("Codex"));
        // Codex ships no model list (its models come live from the CLI) and the template's
        // agents name none: the model stays empty, the CLI's own default, never a made-up id.
        assert_eq!(model, "");
        assert_eq!(
            created.ui_meta.as_ref().map(|m| m.fallback_models.clone()),
            Some(Vec::new())
        );
        assert!(agent_config_path(tmp.path(), &created.id).exists());

        let (ver_status, agent_versions): (_, Vec<EntityVersionSummary>) = send_json(
            &daemon,
            Method::GET,
            &format!("/api/agents/{}/versions", created.id),
            None,
        )
        .await?;
        assert_eq!(ver_status, StatusCode::OK);
        assert_eq!(agent_versions.len(), 1);
        assert_eq!(agent_versions[0].revision, 1);
    }

    // Flow nodes must reference either the reused agent or one of the newly created agents.
    let valid_ids: HashSet<_> = std::iter::once(existing_agent.id.clone())
        .chain(resp.created_agents.iter().map(|a| a.id.clone()))
        .collect();
    let bound_ids: Vec<_> = resp
        .flow
        .nodes
        .iter()
        .filter_map(|node| match &node.kind {
            NodeKind::Agent {
                agent_id: Some(id), ..
            } => Some(id.clone()),
            NodeKind::Agent { agent_id: None, .. }
            | NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Code { .. }
            | NodeKind::Harness { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. } => None,
        })
        .collect();
    assert_eq!(bound_ids.len(), 4);
    assert!(bound_ids.iter().all(|id| valid_ids.contains(id)));

    // Flow JSON + file-backed rev 1 history snapshot must exist, while source template is untouched.
    assert!(flow_config_path(tmp.path(), &resp.flow.id).exists());
    assert!(
        tmp.path()
            .join("flows/.history")
            .join(resp.flow.id.as_str())
            .is_dir()
    );
    let (flow_ver_status, flow_versions): (_, Vec<EntityVersionSummary>) = send_json(
        &daemon,
        Method::GET,
        &format!("/api/flows/{}/versions", resp.flow.id),
        None,
    )
    .await?;
    assert_eq!(flow_ver_status, StatusCode::OK);
    assert_eq!(flow_versions.len(), 1);
    assert_eq!(flow_versions[0].revision, 1);
    assert_eq!(std::fs::read_to_string(&tpl_path)?, tpl_before);

    Ok(())
}

#[tokio::test]
async fn instantiate_prefers_installed_settings_default_harness_over_template_provider()
-> TestResult {
    let tmp = TempDir::new()?;
    let daemon = start_daemon(tmp.path(), &["ClaudeCode", "Pi"]).await?;
    delete_seeded_starters(&daemon, &SMALL_FIX_STARTERS).await?;

    let (settings_status, _): (_, serde_json::Value) = send_json(
        &daemon,
        Method::PUT,
        "/api/settings",
        Some(serde_json::json!({ "default_orchestrator_harness": "Pi" })),
    )
    .await?;
    assert_eq!(settings_status, StatusCode::OK);

    let (status, resp): (_, InstantiateTemplateResponse) = send_json(
        &daemon,
        Method::POST,
        "/api/flow-graph-templates/tpl_small_fix/instantiate",
        Some(serde_json::json!({})),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(resp.flow.name, "Small Fix");
    assert!(resp.reused_agent_ids.is_empty());
    assert_eq!(resp.created_agents.len(), 4);
    for created in &resp.created_agents {
        let AgentRuntimeConfig::CliHarness { provider, .. } = &created.runtime else {
            return Err("expected CliHarness runtime".into());
        };
        assert_eq!(provider, &HarnessId::new("Pi"));
        assert_eq!(
            created.ui_meta.as_ref().map(|m| m.fallback_models.clone()),
            Some(Vec::new())
        );
    }

    Ok(())
}

#[tokio::test]
async fn instantiate_returns_422_when_zero_clis_are_installed() -> TestResult {
    let tmp = TempDir::new()?;
    let daemon = start_daemon(tmp.path(), &[]).await?;
    delete_seeded_starters(&daemon, &SMALL_FIX_STARTERS).await?;

    let (status, err): (_, ApiErrorEnvelope) = send_json(
        &daemon,
        Method::POST,
        "/api/flow-graph-templates/tpl_small_fix/instantiate",
        Some(serde_json::json!({})),
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err.status, 422);
    assert!(err.detail.contains("no installed CLI harness"));

    let (flows_status, flows): (_, Vec<serde_json::Value>) =
        send_json(&daemon, Method::GET, "/api/flows", None).await?;
    assert_eq!(flows_status, StatusCode::OK);
    assert!(flows.is_empty());

    let (agents_status, agents): (_, Vec<AgentProfile>) =
        send_json(&daemon, Method::GET, "/api/agents", None).await?;
    assert_eq!(agents_status, StatusCode::OK);
    for id in SMALL_FIX_STARTERS {
        assert!(!agents.iter().any(|a| a.id.as_str() == id));
    }

    Ok(())
}
