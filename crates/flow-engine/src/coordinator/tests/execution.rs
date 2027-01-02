#[cfg(test)]
mod cases {
    use std::{
        collections::BTreeMap,
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };

    use async_trait::async_trait;
    use flow_contracts::{
        AssetKind, AssetStore, ContractError, ContractResult, DataPredicate, EdgeInteraction,
        EdgeKind, FlowGraph, FlowId, FlowNode, FlowValue, HarnessId, HarnessOutcome, LogStream,
        LoopPolicy, NodeExecutionRequest, NodeExecutionResult, NodeExecutor, NodeId, NodeKind,
        NodePosition, NodeRunStatus, PortId, QuotaStatus, RawLogChunk, RunEvent, RunEventSink,
        RunId, RunStatus, TokenUsage, ValidationError, WorkspacePaths, WorktreeDriver,
        default_ports_for_kind, ports,
    };
    use serde_json::json;
    use tempfile::TempDir;
    use tokio::sync::{Mutex, mpsc};
    use tokio_util::sync::CancellationToken;

    use super::super::harness::*;
    use crate::{
        coordinator::{
            CoordinatorConfig, CoordinatorServices, EngineError, FlowCoordinator, NoopEventSink,
            RunExecutionReport, loop_policy::with_given,
        },
        executors::{DefaultNodeExecutorRegistry, LeaseTrackingWorktreeDriver},
    };

    #[tokio::test]
    async fn parallel_fan_out_executes_concurrently_bounded_by_semaphore() -> TestResult {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());

        let active = Arc::new(AtomicUsize::new(0));
        let max_observed = Arc::new(AtomicUsize::new(0));
        let active_clone = Arc::clone(&active);
        let max_clone = Arc::clone(&max_observed);

        let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, log_tx, _cancel| {
            let active = Arc::clone(&active_clone);
            let max_observed = Arc::clone(&max_clone);
            async move {
                let now_active = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_observed.fetch_max(now_active, Ordering::SeqCst);

                let _ = log_tx
                    .send(RawLogChunk {
                        node_id: req.node_id.clone(),
                        stream: LogStream::Stdout,
                        bytes: format!("running {}", req.node_id).into_bytes(),
                        timestamp_unix_ms: 1,
                    })
                    .await;
                tokio::fs::write(&req.log_file, format!("log for {}\n", req.node_id)).await?;

                tokio::time::sleep(Duration::from_millis(80)).await;
                active.fetch_sub(1, Ordering::SeqCst);

                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage {
                        input_tokens: 10,
                        output_tokens: 5,
                    },
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: Some(json!({ "node": req.node_id.as_str() })),
                    stdout_text: format!("ok:{}", req.node_id),
                    captured_files: Vec::new(),
                })
            }
        }));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                asset_store: Arc::clone(&assets) as Arc<dyn AssetStore>,
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        let graph = FlowGraph {
            id: FlowId::from("fanout"),
            name: "Fan Out".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                make_harness("branch_a"),
                make_harness("branch_b"),
                make_harness("branch_c"),
            ],
            edges: vec![
                make_edge(
                    "e_a",
                    "input_ws",
                    ports::INPUT_OUT,
                    "branch_a",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_b",
                    "input_ws",
                    ports::INPUT_OUT,
                    "branch_b",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_c",
                    "input_ws",
                    ports::INPUT_OUT,
                    "branch_c",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
            ],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-fanout"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(report.total_tokens.total(), 45);
        // Must execute concurrently (>= 2) and respect semaphore cap (<= 2).
        assert_eq!(max_observed.load(Ordering::SeqCst), 2);

        // Parallel fan-out must always create fresh isolated worktrees (`exclusive_handoff = false`).
        let acquires = worktrees.acquires.lock().await;
        assert_eq!(acquires.len(), 3);
        assert!(acquires.iter().all(|a| !a.exclusive_handoff));
        drop(acquires);

        // All worktree leases released cleanly.
        assert!(worktrees.active_leases.lock().await.is_empty());
        assert_eq!(worktrees.releases.lock().await.len(), 3);

        // Log files were sealed into CAS and events emitted.
        let events = sink.events.lock().await;
        let sealed_count = events
            .iter()
            .filter(|ev| match ev {
                RunEvent::NodeLogSealed { .. } => true,
                RunEvent::RunStateChanged { .. }
                | RunEvent::NodeStateChanged { .. }
                | RunEvent::NodeTelemetry { .. }
                | RunEvent::NodeLogChunk { .. }
                | RunEvent::NodeOutputProduced { .. }
                | RunEvent::LoopBreakTriggered { .. }
                | RunEvent::GuardWarning(_) => false,
            })
            .count();
        assert_eq!(sealed_count, 3);
        let chunk_count = events
            .iter()
            .filter(|ev| match ev {
                RunEvent::NodeLogChunk { .. } => true,
                RunEvent::RunStateChanged { .. }
                | RunEvent::NodeStateChanged { .. }
                | RunEvent::NodeTelemetry { .. }
                | RunEvent::NodeOutputProduced { .. }
                | RunEvent::LoopBreakTriggered { .. }
                | RunEvent::NodeLogSealed { .. }
                | RunEvent::GuardWarning(_) => false,
            })
            .count();
        assert_eq!(chunk_count, 3);

        Ok(())
    }

    #[tokio::test]
    async fn active_cancellation_releases_all_worktree_leases_cleanly() -> TestResult {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());

        let (started_tx, mut started_rx) = mpsc::channel::<NodeId>(4);
        let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _log_tx, cancel| {
            let started_tx = started_tx.clone();
            async move {
                let _ = started_tx.send(req.node_id.clone()).await;
                cancel.cancelled().await;
                Err(ContractError::Cancelled)
            }
        }));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                asset_store: Arc::clone(&assets) as Arc<dyn AssetStore>,
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        let graph = FlowGraph {
            id: FlowId::from("cancel-test"),
            name: "Cancel Test".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                make_harness("worker_a"),
                make_harness("worker_b"),
            ],
            edges: vec![
                make_edge(
                    "e_a",
                    "input_ws",
                    ports::INPUT_OUT,
                    "worker_a",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_b",
                    "input_ws",
                    ports::INPUT_OUT,
                    "worker_b",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
            ],
            ui_meta: None,
        };

        let cancel = CancellationToken::new();
        let cancel_trigger = cancel.clone();
        let trigger_task = tokio::spawn(async move {
            // Wait until both workers have acquired worktrees and entered execute().
            let _ = started_rx.recv().await;
            let _ = started_rx.recv().await;
            cancel_trigger.cancel();
        });

        let result = coordinator
            .execute_flow(
                RunId::from("run-cancel"),
                WorkspacePaths::of(tmp.path()),
                graph,
                cancel,
            )
            .await;

        let _ = trigger_task.await;

        let is_cancelled = match result {
            Err(EngineError::Cancelled) => true,
            Ok(_)
            | Err(
                EngineError::Validation(_) | EngineError::Contract(_) | EngineError::Execution(_),
            ) => false,
        };
        assert!(is_cancelled);

        // Both worktrees were acquired and both were cleanly released.
        assert_eq!(worktrees.acquires.lock().await.len(), 2);
        assert_eq!(worktrees.releases.lock().await.len(), 2);
        assert!(worktrees.active_leases.lock().await.is_empty());

        // Terminal RunStateChanged must be Cancelled.
        let events = sink.events.lock().await;
        let last_run_status = events.iter().rev().find_map(|ev| match ev {
            RunEvent::RunStateChanged { status, .. } => Some(*status),
            RunEvent::NodeStateChanged { .. }
            | RunEvent::NodeTelemetry { .. }
            | RunEvent::NodeLogChunk { .. }
            | RunEvent::NodeOutputProduced { .. }
            | RunEvent::LoopBreakTriggered { .. }
            | RunEvent::NodeLogSealed { .. }
            | RunEvent::GuardWarning(_) => None,
        });
        assert_eq!(last_run_status, Some(RunStatus::Cancelled));

        Ok(())
    }

    #[tokio::test]
    async fn skip_propagation_skips_downstream_harness_nodes_without_executing() -> TestResult {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());

        let invocations = Arc::new(AtomicUsize::new(0));
        let inv_clone = Arc::clone(&invocations);
        let harness = Arc::new(ScriptedHarnessAdapter::new(
            move |_req, _log_tx, _cancel| {
                let inv = Arc::clone(&inv_clone);
                async move {
                    inv.fetch_add(1, Ordering::SeqCst);
                    Ok(HarnessOutcome {
                        exit_code: 0,
                        token_usage: TokenUsage::default(),
                        quota_status: QuotaStatus::Healthy,
                        stdout_json: None,
                        stdout_text: String::new(),
                        captured_files: Vec::new(),
                    })
                }
            },
        ));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: worktrees,
                asset_store: assets,
                harness_adapter: harness,
                event_sink: sink,
            },
        );

        let graph = FlowGraph {
            id: FlowId::from("skip-dag"),
            name: "Skip DAG".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "in_skip",
                    NodeKind::Input {
                        value: FlowValue::Skip,
                    },
                ),
                make_harness("h1"),
                make_harness("h2"),
            ],
            edges: vec![
                make_edge(
                    "e1",
                    "in_skip",
                    ports::INPUT_OUT,
                    "h1",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e2",
                    "h1",
                    ports::HARNESS_OUT_TEXT,
                    "h2",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
            ],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-skip"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(invocations.load(Ordering::SeqCst), 0);
        assert_eq!(
            report.nodes.get(&NodeId::from("h1")).map(|s| s.status),
            Some(NodeRunStatus::Skipped)
        );
        assert_eq!(
            report.nodes.get(&NodeId::from("h2")).map(|s| s.status),
            Some(NodeRunStatus::Skipped)
        );

        Ok(())
    }

    /// fix/006-tail (ii): a talk line back and a handoff to the next round hand nothing on
    /// within the run (as the validator reads them): `a` does not wait for `b`'s talk line, nor
    /// `b` for its own next round, so both run once.
    #[tokio::test]
    async fn talk_lines_and_next_round_links_leave_no_node_waiting() -> TestResult {
        let tmp = TempDir::new()?;
        let invocations = Arc::new(AtomicUsize::new(0));
        let inv_clone = Arc::clone(&invocations);
        let harness = Arc::new(ScriptedHarnessAdapter::new(
            move |_req, _log_tx, _cancel| {
                let inv = Arc::clone(&inv_clone);
                async move {
                    inv.fetch_add(1, Ordering::SeqCst);
                    Ok(HarnessOutcome {
                        exit_code: 0,
                        token_usage: TokenUsage::default(),
                        quota_status: QuotaStatus::Healthy,
                        stdout_json: None,
                        stdout_text: "said".to_owned(),
                        captured_files: Vec::new(),
                    })
                }
            },
        ));
        let coordinator = FlowCoordinator::new(
            CoordinatorConfig::default(),
            CoordinatorServices {
                worktree_driver: Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf())),
                asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                harness_adapter: harness,
                event_sink: Arc::new(RecordingEventSink::new()),
            },
        );
        let (text, prompt, feedback) = (
            ports::HARNESS_OUT_TEXT,
            ports::HARNESS_IN_PROMPT,
            ports::HARNESS_IN_FEEDBACK,
        );
        let mut talk_back = make_edge("e2", "b", text, "a", feedback, EdgeKind::Forward);
        talk_back.interaction = Some(EdgeInteraction::Conversation);
        let mut next_round = make_edge("e3", "b", text, "b", feedback, EdgeKind::Forward);
        next_round.interaction = Some(EdgeInteraction::NextRound);
        let graph = FlowGraph {
            id: FlowId::from("talk-back"),
            name: "Talk back".to_owned(),
            description: String::new(),
            nodes: vec![make_harness("a"), make_harness("b")],
            edges: vec![
                make_edge("e1", "a", text, "b", prompt, EdgeKind::Forward),
                talk_back,
                next_round,
            ],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-talk-back"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(invocations.load(Ordering::SeqCst), 2);
        for id in ["a", "b"] {
            assert_eq!(
                report.nodes.get(&NodeId::from(id)).map(|s| s.status),
                Some(NodeRunStatus::Succeeded),
                "{id}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn asset_input_materialization_and_captured_file_ingestion() -> TestResult {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());

        let input_asset = assets
            .put_bytes(
                b"reference image bytes",
                "ref.png",
                AssetKind::Image,
                "image/png",
                &NodeId::from("in_asset"),
            )
            .await?;

        let harness = Arc::new(ScriptedHarnessAdapter::new(
            move |req, _log_tx, _cancel| async move {
                let expected_input = req
                    .scratch_dir
                    .join(".flow-inputs")
                    .join(ports::HARNESS_IN_ASSET)
                    .join("ref.png");
                assert!(!req.workdir.join(".flow-inputs").exists());
                let content = tokio::fs::read(&expected_input).await?;
                assert_eq!(content, b"reference image bytes");

                let out_file = req.scratch_dir.join("scene.glb");
                tokio::fs::write(&out_file, b"glTF-binary-payload").await?;

                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage {
                        input_tokens: 15,
                        output_tokens: 25,
                    },
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: None,
                    stdout_text: "rendered".to_owned(),
                    captured_files: vec![out_file],
                })
            },
        ));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: worktrees,
                asset_store: Arc::clone(&assets) as Arc<dyn AssetStore>,
                harness_adapter: harness,
                event_sink: sink,
            },
        );

        let graph = FlowGraph {
            id: FlowId::from("asset-flow"),
            name: "Asset Flow".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "in_asset",
                    NodeKind::Input {
                        value: FlowValue::Asset(input_asset),
                    },
                ),
                make_harness("renderer"),
            ],
            edges: vec![make_edge(
                "e1",
                "in_asset",
                ports::INPUT_OUT,
                "renderer",
                ports::HARNESS_IN_ASSET,
                EdgeKind::Forward,
            )],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-asset"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);
        let Some(renderer_snap) = report.nodes.get(&NodeId::from("renderer")) else {
            panic!("missing renderer snapshot");
        };
        let Some(FlowValue::Asset(out_asset)) = renderer_snap
            .outputs
            .get(&PortId::from(ports::HARNESS_OUT_ASSET))
        else {
            panic!("expected output AssetHandle on HARNESS_OUT_ASSET");
        };
        assert_eq!(out_asset.kind, AssetKind::Model3d);
        assert_eq!(out_asset.mime, "model/gltf-binary");
        assert_eq!(out_asset.filename, "scene.glb");

        Ok(())
    }

    #[tokio::test]
    async fn invalid_graph_rejected_before_emitting_events() -> TestResult {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());
        let harness = Arc::new(ScriptedHarnessAdapter::new(
            |_req, _log_tx, _cancel| async {
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage::default(),
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: None,
                    stdout_text: String::new(),
                    captured_files: Vec::new(),
                })
            },
        ));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: worktrees,
                asset_store: assets,
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        let invalid_graph = FlowGraph {
            id: FlowId::from("bad-cycle"),
            name: "Bad Cycle".to_owned(),
            description: String::new(),
            nodes: vec![make_harness("a")],
            edges: vec![make_edge(
                "e_self",
                "a",
                ports::HARNESS_OUT_TEXT,
                "a",
                ports::HARNESS_IN_PROMPT,
                EdgeKind::Forward,
            )],
            ui_meta: None,
        };

        let result = coordinator
            .execute_flow(
                RunId::from("run-invalid"),
                WorkspacePaths::of(tmp.path()),
                invalid_graph,
                CancellationToken::new(),
            )
            .await;

        let got_validation_err = match result {
            Err(EngineError::Validation(errs)) => errs.contains(&ValidationError::UnguardedCycle {
                nodes: vec![NodeId::from("a")],
            }),
            Ok(_)
            | Err(EngineError::Contract(_) | EngineError::Cancelled | EngineError::Execution(_)) => {
                false
            }
        };
        assert!(got_validation_err);
        assert!(sink.events.lock().await.is_empty());

        Ok(())
    }

    #[tokio::test]
    async fn end_node_is_never_scheduled_or_recorded_in_report_or_events() -> TestResult {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());
        let harness = Arc::new(ScriptedHarnessAdapter::new(
            |_req, _log_tx, _cancel| async {
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage {
                        input_tokens: 5,
                        output_tokens: 3,
                    },
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: None,
                    stdout_text: "ok".to_owned(),
                    captured_files: Vec::new(),
                })
            },
        ));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: worktrees,
                asset_store: assets,
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        let start_kind = NodeKind::Start {};
        let (s_in, s_out) = default_ports_for_kind(&start_kind);
        let end_kind = NodeKind::End {};
        let (e_in, e_out) = default_ports_for_kind(&end_kind);

        let graph = FlowGraph {
            id: FlowId::from("flow-with-end"),
            name: "With End".to_owned(),
            description: String::new(),
            nodes: vec![
                FlowNode {
                    id: NodeId::from("node_start"),
                    label: "Start".to_owned(),
                    position: NodePosition::default(),
                    kind: start_kind,
                    inputs: s_in,
                    outputs: s_out,
                    ui_meta: None,
                },
                make_harness("worker"),
                FlowNode {
                    id: NodeId::from("node_end"),
                    label: "End".to_owned(),
                    position: NodePosition::default(),
                    kind: end_kind,
                    inputs: e_in,
                    outputs: e_out,
                    ui_meta: None,
                },
            ],
            edges: vec![make_edge(
                "e_start_worker",
                "node_start",
                ports::START_OUT,
                "worker",
                ports::HARNESS_IN_PROMPT,
                EdgeKind::Forward,
            )],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-with-end"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(
            report
                .nodes
                .get(&NodeId::from("node_start"))
                .map(|s| s.status),
            Some(NodeRunStatus::Succeeded)
        );
        assert_eq!(
            report.nodes.get(&NodeId::from("worker")).map(|s| s.status),
            Some(NodeRunStatus::Succeeded)
        );
        assert!(!report.nodes.contains_key(&NodeId::from("node_end")));

        let events = sink.events.lock().await;
        assert!(!events.iter().any(|ev| match ev {
            RunEvent::NodeStateChanged { node_id, .. }
            | RunEvent::NodeTelemetry { node_id, .. }
            | RunEvent::NodeOutputProduced { node_id, .. }
            | RunEvent::NodeLogChunk { node_id, .. }
            | RunEvent::NodeLogSealed { node_id, .. }
            | RunEvent::LoopBreakTriggered { node_id, .. } => node_id.as_str() == "node_end",
            RunEvent::GuardWarning(w) => w.node_id.as_str() == "node_end",
            RunEvent::RunStateChanged { .. } => false,
        }));

        Ok(())
    }

    struct CountingExecutor {
        key: crate::executors::NodeKindKey,
        counts: Arc<Mutex<BTreeMap<crate::executors::NodeKindKey, usize>>>,
        inner: Arc<dyn NodeExecutor>,
    }

    #[async_trait]
    impl NodeExecutor for CountingExecutor {
        async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
            {
                let mut guard = self.counts.lock().await;
                let count = guard.entry(self.key).or_insert(0);
                *count = count.saturating_add(1);
            }
            self.inner.execute(req).await
        }
    }

    #[tokio::test]
    async fn coordinator_dispatches_start_input_agent_and_loop_controller_through_registry()
    -> TestResult {
        use crate::executors::{
            AgentExecutor, InputExecutor, LoopControllerExecutor, NodeKindKey, StartExecutor,
        };

        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());

        let harness = Arc::new(ScriptedHarnessAdapter::new(
            move |req, _log_tx, _cancel| async move {
                let done = req.iteration >= 2;
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage {
                        input_tokens: 12,
                        output_tokens: 8,
                    },
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: Some(json!({ "done": done })),
                    stdout_text: format!("iter {}", req.iteration),
                    captured_files: Vec::new(),
                })
            },
        ));

        let config = CoordinatorConfig {
            max_concurrency: 2,
            ..CoordinatorConfig::default()
        };
        let lease_tracker = Arc::new(LeaseTrackingWorktreeDriver::new(
            Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>
        ));
        let counts: Arc<Mutex<BTreeMap<NodeKindKey, usize>>> =
            Arc::new(Mutex::new(BTreeMap::new()));

        let wrap = |key: NodeKindKey, inner: Arc<dyn NodeExecutor>| -> Arc<dyn NodeExecutor> {
            Arc::new(CountingExecutor {
                key,
                counts: Arc::clone(&counts),
                inner,
            })
        };

        let mut registry = DefaultNodeExecutorRegistry::empty();
        registry.register(
            NodeKindKey::Start,
            wrap(NodeKindKey::Start, Arc::new(StartExecutor)),
        );
        registry.register(
            NodeKindKey::Input,
            wrap(NodeKindKey::Input, Arc::new(InputExecutor)),
        );
        registry.register(
            NodeKindKey::Agent,
            wrap(
                NodeKindKey::Agent,
                Arc::new(AgentExecutor::new(
                    Arc::clone(&lease_tracker),
                    Arc::clone(&assets) as Arc<dyn AssetStore>,
                    harness,
                    Arc::clone(&sink) as Arc<dyn RunEventSink>,
                )),
            ),
        );
        registry.register(
            NodeKindKey::LoopController,
            wrap(
                NodeKindKey::LoopController,
                Arc::new(LoopControllerExecutor),
            ),
        );

        let coordinator = FlowCoordinator::from_parts(
            config,
            lease_tracker,
            Arc::clone(&sink) as Arc<dyn RunEventSink>,
            Arc::new(registry),
        );

        let policy = LoopPolicy {
            max_iterations: nz(4),
            max_duration_ms: None,
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: vec![DataPredicate::JsonPointerTruthy {
                port: PortId::from(ports::HARNESS_OUT_RESULT),
                pointer: "/done".to_owned(),
            }],
            exit_when: None,
        };

        let graph = FlowGraph {
            id: FlowId::from("registry-dispatch"),
            name: "Registry Dispatch".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node("node_start", NodeKind::Start {}),
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                make_node("loop_ctrl", NodeKind::LoopController { policy }),
                make_harness("worker"),
                make_node("node_end", NodeKind::End {}),
            ],
            edges: vec![
                make_edge(
                    "e_start_worker",
                    "node_start",
                    ports::START_OUT,
                    "worker",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_ws_loop",
                    "input_ws",
                    ports::INPUT_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_loop_cont",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "worker",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_loop_back",
                    "worker",
                    ports::HARNESS_OUT_WORKSPACE,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
            ],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-registry-dispatch"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);

        let recorded = counts.lock().await;
        assert_eq!(recorded.get(&NodeKindKey::Start), Some(&1));
        assert_eq!(recorded.get(&NodeKindKey::Input), Some(&1));
        assert_eq!(recorded.get(&NodeKindKey::Agent), Some(&2));
        // Loop entry pass-through runs once; round break evaluation is a pure planner decision.
        assert_eq!(recorded.get(&NodeKindKey::LoopController), Some(&1));
        drop(recorded);

        assert!(worktrees.active_leases.lock().await.is_empty());

        Ok(())
    }

    #[tokio::test]
    async fn unregistered_node_kind_fails_validation_with_clear_error_before_running() -> TestResult
    {
        use crate::executors::{NodeKindKey, StartExecutor};

        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let sink = Arc::new(RecordingEventSink::new());

        let mut registry = DefaultNodeExecutorRegistry::empty();
        registry.register(NodeKindKey::Start, Arc::new(StartExecutor));

        let coordinator = FlowCoordinator::from_parts(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            Arc::new(LeaseTrackingWorktreeDriver::new(worktrees)),
            Arc::clone(&sink) as Arc<dyn RunEventSink>,
            Arc::new(registry),
        );

        let graph = FlowGraph {
            id: FlowId::from("missing-executor"),
            name: "Missing Executor".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node("node_start", NodeKind::Start {}),
                make_harness("worker_unregistered"),
                make_node("node_end", NodeKind::End {}),
            ],
            edges: vec![make_edge(
                "e1",
                "node_start",
                ports::START_OUT,
                "worker_unregistered",
                ports::HARNESS_IN_PROMPT,
                EdgeKind::Forward,
            )],
            ui_meta: None,
        };

        let result = coordinator
            .execute_flow(
                RunId::from("run-unregistered"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await;

        let message = match result {
            Err(EngineError::Contract(ContractError::InvalidInput(msg))) => msg,
            Ok(_)
            | Err(
                EngineError::Validation(_)
                | EngineError::Contract(_)
                | EngineError::Cancelled
                | EngineError::Execution(_),
            ) => panic!("expected ContractError::InvalidInput for unregistered node kind"),
        };

        assert!(message.contains("flow validation failed"));
        assert!(message.contains("worker_unregistered"));
        assert!(message.contains("Agent"));
        assert!(sink.events.lock().await.is_empty());

        Ok(())
    }

    /// A non-zero exit fails the node, also when the CLI printed a JSON result first (a CLI's
    /// error result, e.g. Claude Code's `is_error` result with exit status 1, is no answer).
    #[tokio::test]
    async fn nonzero_exit_still_emits_node_telemetry_with_spent_tokens() -> TestResult {
        let error_result = serde_json::json!({
            "type": "result", "is_error": true, "result": "The model refused the edit"
        });
        for stdout_json in [None, Some(error_result)] {
            nonzero_exit_fails_with_telemetry(stdout_json).await?;
        }
        Ok(())
    }

    async fn nonzero_exit_fails_with_telemetry(
        stdout_json: Option<serde_json::Value>,
    ) -> TestResult {
        let tmp = TempDir::new()?;
        let sink = Arc::new(RecordingEventSink::new());
        let spent = TokenUsage {
            input_tokens: 40,
            output_tokens: 15,
        };
        let harness = Arc::new(ScriptedHarnessAdapter::new(move |_, _, _| {
            let stdout_json = stdout_json.clone();
            async move {
                Ok(HarnessOutcome {
                    exit_code: 1,
                    token_usage: spent,
                    quota_status: QuotaStatus::Healthy,
                    stdout_json,
                    stdout_text: "compile error".to_owned(),
                    captured_files: Vec::new(),
                })
            }
        }));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf())),
                asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        let graph = FlowGraph {
            id: FlowId::from("failed-usage"),
            name: "Failed Usage".to_owned(),
            description: String::new(),
            nodes: vec![make_harness("worker")],
            edges: Vec::new(),
            ui_meta: None,
        };

        assert!(
            coordinator
                .execute_flow(
                    RunId::from("run-failed-usage"),
                    WorkspacePaths::of(tmp.path()),
                    graph,
                    CancellationToken::new(),
                )
                .await
                .is_err()
        );

        let events = sink.events.lock().await;
        let mut telemetry_idx = None;
        let mut failed_idx = None;
        for (idx, ev) in events.iter().enumerate() {
            if let RunEvent::NodeTelemetry {
                node_id,
                token_usage,
                run_tokens,
                ..
            } = ev
                && node_id.as_str() == "worker"
                && *token_usage == spent
                && *run_tokens == spent
            {
                telemetry_idx = Some(idx);
            }
            if let RunEvent::NodeStateChanged {
                node_id,
                status: NodeRunStatus::Failed,
                ..
            } = ev
                && node_id.as_str() == "worker"
            {
                failed_idx = Some(idx);
            }
        }
        let (Some(t_idx), Some(f_idx)) = (telemetry_idx, failed_idx) else {
            panic!("expected both NodeTelemetry and Failed NodeStateChanged events");
        };
        assert!(t_idx < f_idx);
        Ok(())
    }

    #[tokio::test]
    async fn failed_checkpoint_reports_failed_status_without_rolling_back() -> TestResult {
        let tmp = TempDir::new()?;
        let mut driver = MockWorktreeDriver::new(tmp.path().to_path_buf());
        driver.fail_checkpoint_on_ref = Some("refs/flows/run-ckpt-fail/body/iter_2".to_owned());
        let worktrees = Arc::new(driver);
        let sink = Arc::new(RecordingEventSink::new());

        let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _, _| async move {
            Ok(HarnessOutcome {
                exit_code: 0,
                token_usage: TokenUsage {
                    input_tokens: 10,
                    output_tokens: 5,
                },
                quota_status: QuotaStatus::Healthy,
                stdout_json: Some(json!({ "done": false })),
                stdout_text: format!("iter {}", req.iteration),
                captured_files: Vec::new(),
            })
        }));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        let policy = LoopPolicy {
            max_iterations: nz(4),
            max_duration_ms: None,
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: Vec::new(),
            exit_when: None,
        };
        let graph = FlowGraph {
            id: FlowId::from("ckpt-fail"),
            name: "Checkpoint Fail".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                make_node("loop_ctrl", NodeKind::LoopController { policy }),
                make_harness("body"),
            ],
            edges: vec![
                make_edge(
                    "e1",
                    "input_ws",
                    ports::INPUT_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e2",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "body",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e3",
                    "body",
                    ports::HARNESS_OUT_WORKSPACE,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
            ],
            ui_meta: None,
        };

        assert!(
            coordinator
                .execute_flow(
                    RunId::from("run-ckpt-fail"),
                    WorkspacePaths::of(tmp.path()),
                    graph,
                    CancellationToken::new(),
                )
                .await
                .is_err()
        );
        assert_eq!(worktrees.checkpoints.lock().await.len(), 1);
        assert!(worktrees.rollbacks.lock().await.is_empty());
        assert!(worktrees.active_leases.lock().await.is_empty());

        let events = sink.events.lock().await;
        let mut last_body_status = None;
        let mut iter2_telemetry_tokens = None;
        for ev in events.iter() {
            if let RunEvent::NodeStateChanged {
                node_id, status, ..
            } = ev
                && node_id.as_str() == "body"
            {
                last_body_status = Some(*status);
            }
            if let RunEvent::NodeTelemetry {
                node_id,
                iteration: 2,
                token_usage,
                ..
            } = ev
                && node_id.as_str() == "body"
            {
                iter2_telemetry_tokens = Some(*token_usage);
            }
        }
        assert_eq!(last_body_status, Some(NodeRunStatus::Failed));
        assert_eq!(
            iter2_telemetry_tokens,
            Some(TokenUsage {
                input_tokens: 10,
                output_tokens: 5,
            })
        );
        Ok(())
    }

    #[tokio::test]
    async fn publish_branch_failure_removes_earlier_published_branches() -> TestResult {
        let tmp = TempDir::new()?;
        let mut driver = MockWorktreeDriver::new(tmp.path().to_path_buf());
        driver.fail_publish_on_branch = Some("prometheon/run-run-pub-/branch_b".to_owned());
        let worktrees = Arc::new(driver);
        let sink = Arc::new(RecordingEventSink::new());

        let harness = Arc::new(ScriptedHarnessAdapter::new(
            move |_req, _log_tx, _cancel| async move {
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage::default(),
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: None,
                    stdout_text: "ok".to_owned(),
                    captured_files: Vec::new(),
                })
            },
        ));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        let graph = FlowGraph {
            id: FlowId::from("pub-rollback"),
            name: "Publish Rollback".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                make_harness("branch_a"),
                make_harness("branch_b"),
            ],
            edges: vec![
                make_edge(
                    "ea",
                    "input_ws",
                    ports::INPUT_OUT,
                    "branch_a",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "eb",
                    "input_ws",
                    ports::INPUT_OUT,
                    "branch_b",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
            ],
            ui_meta: None,
        };

        let err = coordinator
            .execute_flow(
                RunId::from("run-pub-1234"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await
            .err()
            .ok_or("expected publish failure")?;
        assert!(err.to_string().contains("prometheon/run-run-pub-/branch_b"));
        assert_eq!(
            worktrees.published_branches.lock().await.as_slice(),
            &[(
                "prometheon/run-run-pub-/branch_a".to_owned(),
                "sha:refs/flows/run-pub-1234/branch_a/iter_1".to_owned()
            )]
        );
        assert_eq!(
            worktrees.deleted_branches.lock().await.as_slice(),
            &[(
                "prometheon/run-run-pub-/branch_a".to_owned(),
                "sha:refs/flows/run-pub-1234/branch_a/iter_1".to_owned()
            )]
        );
        let events = sink.events.lock().await;
        assert!(matches!(
            events.last(),
            Some(RunEvent::RunStateChanged {
                status: RunStatus::Failed,
                ..
            })
        ));
        Ok(())
    }

    #[tokio::test]
    async fn conditional_edges_route_matching_branch_and_default_fallback() -> TestResult {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());

        let harness = Arc::new(ScriptedHarnessAdapter::new(
            |req, _log_tx, _cancel| async move {
                tokio::fs::write(&req.log_file, "ok\n").await?;
                let verdict = if req.node_id.as_str() == "producer" {
                    "needs_fix"
                } else {
                    "done"
                };
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage {
                        input_tokens: 5,
                        output_tokens: 5,
                    },
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: Some(serde_json::json!({ "verdict": verdict })),
                    stdout_text: verdict.to_owned(),
                    captured_files: Vec::new(),
                })
            },
        ));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: worktrees,
                asset_store: assets,
                harness_adapter: harness,
                event_sink: sink,
            },
        );

        let mut e_approved = make_edge(
            "e_approved",
            "producer",
            ports::HARNESS_OUT_RESULT,
            "on_approved",
            ports::HARNESS_IN_FEEDBACK,
            EdgeKind::Forward,
        );
        e_approved.when = Some("verdict == 'approved'".to_owned());

        let mut e_default = make_edge(
            "e_default",
            "producer",
            ports::HARNESS_OUT_RESULT,
            "on_default",
            ports::HARNESS_IN_FEEDBACK,
            EdgeKind::Forward,
        );
        e_default.is_default = Some(true);

        let graph = FlowGraph {
            id: FlowId::from("conditional-edges"),
            name: "Conditional Edges".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node("start", NodeKind::Start {}),
                make_harness("producer"),
                make_harness("on_approved"),
                make_harness("on_default"),
                make_node("end", NodeKind::End {}),
            ],
            edges: vec![
                make_edge(
                    "e_start",
                    "start",
                    ports::START_OUT,
                    "producer",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                e_approved,
                e_default,
            ],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-cond-edges"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(
            report
                .nodes
                .get(&NodeId::from("on_approved"))
                .map(|s| s.status),
            Some(NodeRunStatus::Skipped)
        );
        assert_eq!(
            report
                .nodes
                .get(&NodeId::from("on_default"))
                .map(|s| s.status),
            Some(NodeRunStatus::Succeeded)
        );
        Ok(())
    }

    #[tokio::test]
    async fn the_values_a_session_was_given_reach_each_node_and_each_condition() -> TestResult {
        let given = BTreeMap::from([("way".to_owned(), "picture".to_owned())]);
        let answer = FlowValue::Json(json!({ "open": true }));
        let edge_ctx = with_given(
            crate::expr::build_eval_context(&answer, None, None, 1, None),
            &given,
        );
        assert_eq!(
            edge_ctx[flow_contracts::GIVEN_ROOT],
            json!({ "way": "picture" })
        );
        assert_eq!(edge_ctx["output"], json!({ "open": true }));

        struct GivenProbe(Arc<Mutex<Vec<BTreeMap<String, String>>>>);
        #[async_trait]
        impl NodeExecutor for GivenProbe {
            async fn execute(
                &self,
                req: NodeExecutionRequest,
            ) -> ContractResult<NodeExecutionResult> {
                self.0.lock().await.push(req.given);
                Ok(NodeExecutionResult::default())
            }
        }
        let tmp = TempDir::new()?;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let probe: Arc<dyn NodeExecutor> = Arc::new(GivenProbe(Arc::clone(&seen)));
        let no_agent = Arc::new(ScriptedHarnessAdapter::new(|_, _, _| async {
            Err(ContractError::Other("no agent runs here".to_owned()))
        }));
        let coordinator = FlowCoordinator::with_custom_executors(
            CoordinatorConfig::default(),
            CoordinatorServices {
                worktree_driver: Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf())),
                asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                harness_adapter: no_agent,
                event_sink: Arc::new(NoopEventSink),
            },
            |registry, _| {
                registry.register(crate::executors::NodeKindKey::Agent, probe);
            },
        );
        let graph = FlowGraph {
            id: FlowId::from("given"),
            name: "Given".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node("start", NodeKind::Start {}),
                make_harness("maker"),
            ],
            edges: vec![make_edge(
                "e_in",
                "start",
                ports::START_OUT,
                "maker",
                ports::HARNESS_IN_FEEDBACK,
                EdgeKind::Forward,
            )],
            ui_meta: Some(flow_contracts::FlowGraphUiMeta {
                given: Some(given.clone()),
                ..Default::default()
            }),
        };
        let (ws, cancel) = (WorkspacePaths::of(tmp.path()), CancellationToken::new());
        let report =
            (coordinator.execute_flow(RunId::from("run-given"), ws, graph, cancel)).await?;
        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(*seen.lock().await, vec![given]);
        Ok(())
    }

    /// An agent that answers from a script, keyed by node, and records what it was given. Like a
    /// CLI, it has a `result` only when its answer is JSON.
    struct ScriptedAgent {
        answers: BTreeMap<&'static str, &'static str>,
        given: Mutex<BTreeMap<NodeId, BTreeMap<PortId, FlowValue>>>,
    }

    #[async_trait]
    impl NodeExecutor for ScriptedAgent {
        async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
            let answer = self
                .answers
                .get(req.node.id.as_str())
                .copied()
                .unwrap_or("done");
            let text = (
                PortId::from(ports::HARNESS_OUT_TEXT),
                FlowValue::Text(answer.to_owned()),
            );
            let mut outputs = BTreeMap::from([text]);
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(answer) {
                outputs.insert(
                    PortId::from(ports::HARNESS_OUT_RESULT),
                    FlowValue::Json(json),
                );
            }
            if let Some(ws) = req.inputs.get(&PortId::from(ports::HARNESS_IN_WORKSPACE)) {
                outputs.insert(PortId::from(ports::HARNESS_OUT_WORKSPACE), ws.clone());
            }
            self.given
                .lock()
                .await
                .insert(req.node.id.clone(), req.inputs);
            Ok(NodeExecutionResult {
                outputs,
                ..NodeExecutionResult::default()
            })
        }
    }

    async fn run_with_scripted_agents(
        graph: FlowGraph,
        answers: &[(&'static str, &'static str)],
    ) -> Result<
        (
            RunExecutionReport,
            BTreeMap<NodeId, BTreeMap<PortId, FlowValue>>,
        ),
        Box<dyn std::error::Error>,
    > {
        let tmp = TempDir::new()?;
        let agent = Arc::new(ScriptedAgent {
            answers: answers.iter().copied().collect(),
            given: Mutex::new(BTreeMap::new()),
        });
        let registered = Arc::clone(&agent);
        let coordinator = FlowCoordinator::with_custom_executors(
            CoordinatorConfig::default(),
            CoordinatorServices {
                worktree_driver: Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf())),
                asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                harness_adapter: Arc::new(ScriptedHarnessAdapter::new(|_, _, _| async {
                    Err(ContractError::InvalidInput(
                        "no harness in this test".to_owned(),
                    ))
                })),
                event_sink: Arc::new(NoopEventSink),
            },
            move |registry, _| {
                registry.register(crate::executors::NodeKindKey::Agent, registered);
            },
        );
        let report = coordinator
            .execute_flow(
                RunId::from("run-scripted"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;
        let given = agent.given.lock().await.clone();
        Ok((report, given))
    }

    #[tokio::test]
    async fn a_value_on_a_port_wins_over_a_skip_in_either_order_of_the_connections() -> TestResult {
        use flow_contracts::PortDataType;

        let ws = FlowValue::Workspace(base_workspace_snapshot(Path::new("/repo")));
        let input = |id: &str, value: FlowValue| make_node(id, NodeKind::Input { value });
        let edge = |id: &str, from: &str, port: &str| {
            make_edge(
                id,
                from,
                ports::INPUT_OUT,
                "checker",
                port,
                EdgeKind::Forward,
            )
        };
        let routed = [
            edge("e_report", "owner_report", ports::HARNESS_IN_PROMPT),
            edge("e_ws", "owner_ws", ports::HARNESS_IN_WORKSPACE),
        ];
        // "Not this card": a skip input per port type, as a card's run graph makes them.
        let not_this_card = [
            edge("e_skip_report", "skip_text", ports::HARNESS_IN_PROMPT),
            edge("e_skip_ws", "skip_ws", ports::HARNESS_IN_WORKSPACE),
        ];
        let skip = |id: &str, ty: PortDataType| {
            let mut node = input(id, FlowValue::Skip);
            node.outputs.iter_mut().for_each(|p| p.data_type = ty);
            node
        };
        for skip_first in [false, true] {
            let edges = if skip_first {
                not_this_card.iter().chain(&routed).cloned().collect()
            } else {
                routed.iter().chain(&not_this_card).cloned().collect()
            };
            let graph = FlowGraph {
                id: FlowId::from("skip-and-value"),
                name: "Skip and value".to_owned(),
                description: String::new(),
                nodes: vec![
                    input("owner_report", FlowValue::Text("owner's report".to_owned())),
                    input("owner_ws", ws.clone()),
                    skip("skip_text", PortDataType::Text),
                    skip("skip_ws", PortDataType::Workspace),
                    make_harness("checker"),
                ],
                edges,
                ui_meta: None,
            };
            let (report, given) = run_with_scripted_agents(graph, &[]).await?;
            assert_eq!(
                report.status,
                RunStatus::Succeeded,
                "skip first: {skip_first}"
            );
            let checker = given.get(&NodeId::from("checker"));
            let port = |p: &str| checker.and_then(|i| i.get(&PortId::from(p))).cloned();
            assert_eq!(
                port(ports::HARNESS_IN_PROMPT),
                Some(FlowValue::Text("owner's report".to_owned())),
                "skip first: {skip_first}"
            );
            assert_eq!(
                port(ports::HARNESS_IN_WORKSPACE),
                Some(ws.clone()),
                "skip first: {skip_first}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn the_shipped_teams_checker_reads_the_report_of_the_cards_developer() -> TestResult {
        use flow_contracts::{FlowConfigFile, FlowEngineBackend as _, SessionCard};

        use crate::session_engine::{routing::card_run_graph, slice_compiler::compile_turn_slice};

        let cfg: FlowConfigFile = serde_json::from_str(include_str!(
            "../../../../../definitions/flows/tpl_software_factory.json"
        ))?;
        let graph = crate::TurnRoundFlowEngine.compile_config_to_graph(&cfg)?;
        let step = (graph.ui_meta.iter())
            .flat_map(|m| m.turns.iter())
            .find(|t| t.id.as_str() == "turn_3_impl")
            .cloned()
            .ok_or("no implementation step")?;
        let card: SessionCard = serde_json::from_value(json!({"id":"crd_1","session_id":"ses_1",
            "code":"C-1","title":"API","brief":"","column":"Backlog","group_name":null,
            "folder_id":"fld_1","tags":[],"depends_on_codes":[],"assigned_agent_name":null,
            "author_name":"PM","round":1,"iteration":0,"max_iterations":3,"size":"M",
            "branch_name":null,"commits_count":0,"passed_qa_first_try":false,"sent_back_count":0,
            "total_tokens":0,"updated_at_utc_ms":1,"owner_tag":"backend"}))?;
        let entry = BTreeMap::from([
            (
                (
                    NodeId::from("agent-pm"),
                    PortId::from(ports::HARNESS_OUT_RESULT),
                ),
                FlowValue::Json(json!({"cards": [{"code": "C-1", "tag": "backend"}]})),
            ),
            (
                (
                    NodeId::from("agent-pm"),
                    PortId::from(ports::HARNESS_OUT_WORKSPACE),
                ),
                FlowValue::Workspace(base_workspace_snapshot(Path::new("/repo"))),
            ),
        ]);
        let run = card_run_graph(&graph, &step.id, &card);
        let slice =
            compile_turn_slice(&run, &step, &[], &entry, None).map_err(|e| format!("{e:?}"))?;
        let report_text = "Backend: added the /login route; 4 tests pass.";
        let (report, given) = run_with_scripted_agents(
            slice.graph.clone(),
            &[
                ("agent-backend-dev", report_text),
                ("agent-qa", r#"{"verdict":"approved"}"#),
            ],
        )
        .await?;
        assert_eq!(report.status, RunStatus::Succeeded);
        assert!(!given.contains_key(&NodeId::from("agent-frontend-dev")));
        let qa_prompt = given
            .get(&NodeId::from("agent-qa"))
            .and_then(|i| i.get(&PortId::from(ports::HARNESS_IN_PROMPT)));
        assert_eq!(qa_prompt, Some(&FlowValue::Text(report_text.to_owned())));

        // What QA's CLI is given: the node bound from its agent file, rendered with the static
        // brief a card's run sets and the inputs QA received.
        let profiles = [
            include_str!("../../../../../definitions/agents/agt_starter_backend.json"),
            include_str!("../../../../../definitions/agents/agt_starter_qa.json"),
        ]
        .map(serde_json::from_str::<flow_contracts::AgentConfigFile>)
        .into_iter()
        .map(|cfg| cfg.map(|c| crate::draft_agent_to_provisional_profile(&c, 1)))
        .map(|p| p.map(|p| (p.id.clone(), p)))
        .collect::<Result<BTreeMap<_, _>, _>>()?;
        let binaries = (profiles.values())
            .filter_map(|p| match &p.runtime {
                flow_contracts::AgentRuntimeConfig::CliHarness { provider, .. } => {
                    Some((provider.clone(), PathBuf::from("/fake/cli")))
                }
                flow_contracts::AgentRuntimeConfig::CustomProgram { .. } => None,
            })
            .collect();
        let brief = BTreeMap::from([("brief".to_owned(), "The session's brief.".to_owned())]);
        let bound = crate::bind_agent_nodes(
            &slice.graph,
            &profiles,
            &AnyHarness,
            &binaries,
            None,
            &brief,
        )
        .map_err(|e| format!("{e:?}"))?;
        let qa = bound.nodes.iter().find(|n| n.id.as_str() == "agent-qa");
        let Some(NodeKind::Harness {
            prompt_template,
            static_vars,
            ..
        }) = qa.map(|n| &n.kind)
        else {
            return Err("agent-qa was not bound".into());
        };
        let qa_inputs = given
            .get(&NodeId::from("agent-qa"))
            .cloned()
            .unwrap_or_default();
        let vars = crate::project_rules::node_prompt_variables(static_vars.as_ref(), &qa_inputs);
        let rendered = crate::project_rules::render_node_prompt(prompt_template, &vars);
        assert!(rendered.contains("The session's brief."), "{rendered}");
        assert!(rendered.contains(report_text), "{rendered}");
        Ok(())
    }

    /// One harness class that answers to every harness id.
    struct AnyHarness;

    impl flow_contracts::CliHarnessBackend for AnyHarness {
        fn harness_id(&self) -> HarnessId {
            HarnessId::new("any")
        }
        fn class_name(&self) -> &'static str {
            "AnyHarness"
        }
        fn display_name(&self) -> &'static str {
            "Any"
        }
        fn binary_name(&self) -> &'static str {
            "any"
        }
        fn capabilities(&self) -> Vec<String> {
            Vec::new()
        }
        fn build_agent_invocation_args(
            &self,
            _: &str,
            _: Option<flow_contracts::EffortId>,
            _: &str,
            prompt: &str,
            _: &[String],
        ) -> Vec<String> {
            vec![prompt.to_owned()]
        }
    }

    impl flow_contracts::HarnessRegistry for AnyHarness {
        fn get(&self, _: &HarnessId) -> Option<Arc<dyn flow_contracts::CliHarnessBackend>> {
            Some(Arc::new(AnyHarness))
        }
        fn all(&self) -> Vec<Arc<dyn flow_contracts::CliHarnessBackend>> {
            vec![Arc::new(AnyHarness)]
        }
        fn descriptor(&self, _: &HarnessId) -> Option<flow_contracts::HarnessDescriptor> {
            None
        }
    }

    #[tokio::test]
    async fn an_approval_pair_takes_its_false_edge_only_when_the_answer_cannot_be_read()
    -> TestResult {
        // (checker's answer, port of the true edge, port of the false edge, who gets work)
        for (answer, true_port, false_port, want) in [
            // One port, unreadable answer: the false edge, fail closed.
            (
                "Looks fine to me",
                ports::HARNESS_OUT_TEXT,
                ports::HARNESS_OUT_TEXT,
                "dev",
            ),
            // Readable approval, but the true edge's port is empty (no JSON): nobody, as before.
            (
                "approved",
                ports::HARNESS_OUT_RESULT,
                ports::HARNESS_OUT_TEXT,
                "",
            ),
        ] {
            let mut to_ship = make_edge(
                "e_ship",
                "checker",
                true_port,
                "ship",
                ports::HARNESS_IN_FEEDBACK,
                EdgeKind::Forward,
            );
            to_ship.when = Some("approved == true".to_owned());
            let mut to_dev = make_edge(
                "e_dev",
                "checker",
                false_port,
                "dev",
                ports::HARNESS_IN_FEEDBACK,
                EdgeKind::Forward,
            );
            to_dev.when = Some("approved == false".to_owned());
            let graph = FlowGraph {
                id: FlowId::from("approval-pair"),
                name: "Approval pair".to_owned(),
                description: String::new(),
                nodes: vec![
                    make_node(
                        "work",
                        NodeKind::Input {
                            value: FlowValue::Text("work".to_owned()),
                        },
                    ),
                    make_harness("checker"),
                    make_harness("ship"),
                    make_harness("dev"),
                ],
                edges: vec![
                    make_edge(
                        "e_in",
                        "work",
                        ports::INPUT_OUT,
                        "checker",
                        ports::HARNESS_IN_PROMPT,
                        EdgeKind::Forward,
                    ),
                    to_ship,
                    to_dev,
                ],
                ui_meta: None,
            };
            let (report, given) = run_with_scripted_agents(graph, &[("checker", answer)]).await?;
            assert_eq!(report.status, RunStatus::Succeeded, "{answer}");
            let ran: Vec<&str> = ["ship", "dev"]
                .into_iter()
                .filter(|n| given.contains_key(&NodeId::from(*n)))
                .collect();
            assert_eq!(ran.join(","), want, "{answer}");
        }
        Ok(())
    }
}
