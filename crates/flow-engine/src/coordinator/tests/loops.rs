#[cfg(test)]
mod cases {
    use std::{
        path::Path,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };

    use flow_contracts::{
        AssetStore, BreakReason, DataPredicate, EdgeKind, FlowGraph, FlowId, FlowValue,
        GitSnapshot, HarnessOutcome, LoopPolicy, NodeId, NodeKind, NodeRunStatus, PortId,
        QuotaStatus, RunEvent, RunEventSink, RunId, RunStatus, TokenUsage, WorkspacePaths,
        WorktreeDriver, ports,
    };
    use serde_json::json;
    use tempfile::TempDir;
    use tokio::sync::Mutex;
    use tokio_util::sync::CancellationToken;

    use super::super::harness::*;
    use crate::coordinator::{
        CoordinatorConfig, CoordinatorServices, FlowCoordinator, NoopEventSink,
    };

    #[tokio::test]
    async fn bounded_cycle_breaks_on_iteration_2_and_post_node_runs_only_after_break() -> TestResult
    {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());

        let execution_log: Arc<Mutex<Vec<(NodeId, u32)>>> = Arc::new(Mutex::new(Vec::new()));
        let exec_log_clone = Arc::clone(&execution_log);

        let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _log_tx, _cancel| {
            let execution_log = Arc::clone(&exec_log_clone);
            async move {
                execution_log
                    .lock()
                    .await
                    .push((req.node_id.clone(), req.iteration));

                if req.node_id.as_str() == "body" {
                    let tests_passed = req.iteration >= 2;
                    Ok(HarnessOutcome {
                        exit_code: 0,
                        token_usage: TokenUsage {
                            input_tokens: 100,
                            output_tokens: 50,
                        },
                        quota_status: QuotaStatus::Healthy,
                        stdout_json: Some(json!({ "tests_passed": tests_passed })),
                        stdout_text: format!("body iter {}", req.iteration),
                        captured_files: Vec::new(),
                    })
                } else {
                    // Post-loop node verifies it received the workspace produced by iter_2.
                    let ws_ref = match req.inputs.get(&PortId::from(ports::HARNESS_IN_FEEDBACK)) {
                        Some(FlowValue::Workspace(snap)) => snap.hidden_ref.clone(),
                        Some(
                            FlowValue::Text(_)
                            | FlowValue::Json(_)
                            | FlowValue::Asset(_)
                            | FlowValue::Skip,
                        )
                        | None => String::new(),
                    };
                    Ok(HarnessOutcome {
                        exit_code: 0,
                        token_usage: TokenUsage {
                            input_tokens: 20,
                            output_tokens: 10,
                        },
                        quota_status: QuotaStatus::Healthy,
                        stdout_json: Some(json!({ "received_ref": ws_ref })),
                        stdout_text: "post done".to_owned(),
                        captured_files: Vec::new(),
                    })
                }
            }
        }));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 4,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                asset_store: Arc::clone(&assets) as Arc<dyn AssetStore>,
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        let policy = LoopPolicy {
            max_iterations: nz(5),
            max_duration_ms: None,
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: vec![DataPredicate::JsonPointerTruthy {
                port: PortId::from(ports::HARNESS_OUT_RESULT),
                pointer: "/tests_passed".to_owned(),
            }],
            exit_when: None,
        };

        let graph = FlowGraph {
            id: FlowId::from("bounded-loop"),
            name: "Bounded Loop".to_owned(),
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
                make_harness("post"),
            ],
            edges: vec![
                make_edge(
                    "e_entry",
                    "input_ws",
                    ports::INPUT_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_continue",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "body",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_loopback",
                    "body",
                    ports::HARNESS_OUT_WORKSPACE,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
                make_edge(
                    "e_exit",
                    "loop_ctrl",
                    ports::LOOP_EXIT,
                    "post",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
            ],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-loop-ok"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(report.total_tokens.total(), 330);

        // Exact execution sequence: body iter 1, body iter 2, then post iter 1 (ONLY after break!).
        let log = execution_log.lock().await;
        assert_eq!(
            *log,
            vec![
                (NodeId::from("body"), 1),
                (NodeId::from("body"), 2),
                (NodeId::from("post"), 1),
            ]
        );
        drop(log);

        // Worktree reuse on loop iteration 2 (`exclusive_handoff = true`).
        let acquires = worktrees.acquires.lock().await;
        let body_acquires: Vec<&AcquireCall> = acquires
            .iter()
            .filter(|a| a.node_id.as_str() == "body")
            .collect();
        assert_eq!(body_acquires.len(), 2);
        assert!(!body_acquires[0].exclusive_handoff);
        assert!(body_acquires[1].exclusive_handoff);
        drop(acquires);

        // LoopController snapshot records break reason and outputs.
        let Some(loop_snap) = report.nodes.get(&NodeId::from("loop_ctrl")) else {
            panic!("missing loop_ctrl snapshot");
        };
        assert_eq!(loop_snap.iteration, 2);
        assert_eq!(
            loop_snap.break_reason,
            Some(BreakReason::DataConditionMet { predicate_index: 0 })
        );
        assert_eq!(
            loop_snap.outputs.get(&PortId::from(ports::LOOP_CONTINUE)),
            Some(&FlowValue::Skip)
        );

        let Some(post_snap) = report.nodes.get(&NodeId::from("post")) else {
            panic!("missing post snapshot");
        };
        assert_eq!(
            post_snap
                .outputs
                .get(&PortId::from(ports::HARNESS_OUT_RESULT)),
            Some(&FlowValue::Json(json!({
                "received_ref": "refs/flows/run-loop-ok/body/iter_2"
            })))
        );

        assert!(worktrees.active_leases.lock().await.is_empty());

        Ok(())
    }

    #[tokio::test]
    async fn quota_exhausted_on_iteration_3_rolls_back_to_iter_2_and_emits_iter_2_on_exit()
    -> TestResult {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());

        let harness = Arc::new(ScriptedHarnessAdapter::new(
            move |req, _log_tx, _cancel| async move {
                if req.node_id.as_str() == "body" {
                    let quota_status = if req.iteration == 3 {
                        QuotaStatus::Exhausted {
                            provider: "claude".to_owned(),
                            reset_unix_ms: Some(1_700_000_000_000),
                        }
                    } else {
                        QuotaStatus::Healthy
                    };
                    Ok(HarnessOutcome {
                        exit_code: i32::from(req.iteration == 3),
                        token_usage: TokenUsage {
                            input_tokens: 50,
                            output_tokens: 25,
                        },
                        quota_status,
                        stdout_json: Some(json!({ "tests_passed": false })),
                        stdout_text: format!("iter {}", req.iteration),
                        captured_files: Vec::new(),
                    })
                } else {
                    Ok(HarnessOutcome {
                        exit_code: 0,
                        token_usage: TokenUsage::default(),
                        quota_status: QuotaStatus::Healthy,
                        stdout_json: None,
                        stdout_text: "done".to_owned(),
                        captured_files: Vec::new(),
                    })
                }
            },
        ));

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 4,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                asset_store: Arc::clone(&assets) as Arc<dyn AssetStore>,
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        let policy = LoopPolicy {
            max_iterations: nz(5),
            max_duration_ms: None,
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: vec![DataPredicate::JsonPointerTruthy {
                port: PortId::from(ports::HARNESS_OUT_RESULT),
                pointer: "/tests_passed".to_owned(),
            }],
            exit_when: None,
        };

        let graph = FlowGraph {
            id: FlowId::from("quota-rollback"),
            name: "Quota Rollback".to_owned(),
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
                make_harness("post"),
            ],
            edges: vec![
                make_edge(
                    "e_entry",
                    "input_ws",
                    ports::INPUT_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_continue",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "body",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_loopback",
                    "body",
                    ports::HARNESS_OUT_WORKSPACE,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
                make_edge(
                    "e_exit",
                    "loop_ctrl",
                    ports::LOOP_EXIT,
                    "post",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
            ],
            ui_meta: None,
        };

        let run_id = RunId::from("run-quota");
        let report = coordinator
            .execute_flow(
                run_id.clone(),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);

        let expected_iter2_ref = "refs/flows/run-quota/body/iter_2";

        // Rollback must be called exactly once targeting iter_2.
        let rollbacks = worktrees.rollbacks.lock().await;
        assert_eq!(rollbacks.len(), 1);
        assert_eq!(rollbacks[0].hidden_ref, expected_iter2_ref);
        drop(rollbacks);

        // Body status is RolledBack and LoopController.exit emits iter_2 snapshot + QuotaTriggered.
        let Some(body_snap) = report.nodes.get(&NodeId::from("body")) else {
            panic!("missing body snapshot");
        };
        assert_eq!(body_snap.status, NodeRunStatus::RolledBack);

        let Some(loop_snap) = report.nodes.get(&NodeId::from("loop_ctrl")) else {
            panic!("missing loop_ctrl snapshot");
        };
        let expected_reason = BreakReason::QuotaTriggered {
            status: QuotaStatus::Exhausted {
                provider: "claude".to_owned(),
                reset_unix_ms: Some(1_700_000_000_000),
            },
        };
        assert_eq!(loop_snap.break_reason, Some(expected_reason.clone()));
        assert_eq!(
            loop_snap.outputs.get(&PortId::from(ports::LOOP_EXIT)),
            Some(&FlowValue::Workspace(GitSnapshot {
                repo_root: tmp.path().to_path_buf(),
                commit_sha: format!("sha:{expected_iter2_ref}"),
                hidden_ref: expected_iter2_ref.to_owned(),
                diff_asset: None,
                folder_heads: None,
            }))
        );
        assert_eq!(
            loop_snap
                .outputs
                .get(&PortId::from(ports::LOOP_BREAK_REASON)),
            Some(&FlowValue::Json(serde_json::to_value(&expected_reason)?))
        );

        // Verify LoopBreakTriggered event carries rolled_back_to_ref = Some(iter_2).
        let events = sink.events.lock().await;
        let break_event = events.iter().find_map(|ev| match ev {
            RunEvent::LoopBreakTriggered {
                iteration,
                reason,
                rolled_back_to_ref,
                ..
            } => Some((*iteration, reason.clone(), rolled_back_to_ref.clone())),
            RunEvent::RunStateChanged { .. }
            | RunEvent::NodeStateChanged { .. }
            | RunEvent::NodeTelemetry { .. }
            | RunEvent::NodeLogChunk { .. }
            | RunEvent::NodeOutputProduced { .. }
            | RunEvent::NodeLogSealed { .. }
            | RunEvent::GuardWarning(_) => None,
        });
        assert_eq!(
            break_event,
            Some((3, expected_reason, Some(expected_iter2_ref.to_owned())))
        );

        assert!(worktrees.active_leases.lock().await.is_empty());

        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn timeout_break_rolls_back_to_prev_checkpoint_and_preserves_static_inputs() -> TestResult
    {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());

        type PromptLog = Vec<(u32, Option<String>)>;
        let prompts_seen: Arc<Mutex<PromptLog>> = Arc::new(Mutex::new(Vec::new()));
        let prompts_clone = Arc::clone(&prompts_seen);

        let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _log_tx, _cancel| {
            let prompts_seen = Arc::clone(&prompts_clone);
            async move {
                let prompt = match req.inputs.get(&PortId::from(ports::HARNESS_IN_PROMPT)) {
                    Some(FlowValue::Text(s)) => Some(s.clone()),
                    Some(
                        FlowValue::Json(_)
                        | FlowValue::Asset(_)
                        | FlowValue::Workspace(_)
                        | FlowValue::Skip,
                    )
                    | None => None,
                };
                prompts_seen.lock().await.push((req.iteration, prompt));

                if req.iteration == 2 {
                    tokio::time::sleep(Duration::from_millis(60)).await;
                }

                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage {
                        input_tokens: 10,
                        output_tokens: 10,
                    },
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: Some(json!({ "done": false })),
                    stdout_text: format!("iter {}", req.iteration),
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
                asset_store: assets,
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        );

        let policy = LoopPolicy {
            max_iterations: nz(5),
            max_duration_ms: Some(40),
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
            id: FlowId::from("timeout-loop"),
            name: "Timeout Loop".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                make_node(
                    "input_prompt",
                    NodeKind::Input {
                        value: FlowValue::Text("keep fixing".to_owned()),
                    },
                ),
                make_node("loop_ctrl", NodeKind::LoopController { policy }),
                make_harness("body"),
            ],
            edges: vec![
                make_edge(
                    "e_entry",
                    "input_ws",
                    ports::INPUT_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_prompt",
                    "input_prompt",
                    ports::INPUT_OUT,
                    "body",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_cont",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "body",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_back",
                    "body",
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
                RunId::from("run-timeout"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);

        // Static external prompt input was preserved across both iterations.
        let seen = prompts_seen.lock().await;
        assert_eq!(
            *seen,
            vec![
                (1, Some("keep fixing".to_owned())),
                (2, Some("keep fixing".to_owned())),
            ]
        );
        drop(seen);

        // LoopController rolled back iter_2 to iter_1 on TimeoutReached.
        let expected_iter1_ref = "refs/flows/run-timeout/body/iter_1";
        let rollbacks = worktrees.rollbacks.lock().await;
        assert_eq!(rollbacks.len(), 1);
        assert_eq!(rollbacks[0].hidden_ref, expected_iter1_ref);
        drop(rollbacks);

        let Some(loop_snap) = report.nodes.get(&NodeId::from("loop_ctrl")) else {
            panic!("missing loop_ctrl snapshot");
        };
        assert_eq!(loop_snap.break_reason, Some(BreakReason::TimeoutReached));
        assert_eq!(
            loop_snap.outputs.get(&PortId::from(ports::LOOP_EXIT)),
            Some(&FlowValue::Workspace(GitSnapshot {
                repo_root: tmp.path().to_path_buf(),
                commit_sha: format!("sha:{expected_iter1_ref}"),
                hidden_ref: expected_iter1_ref.to_owned(),
                diff_asset: None,
                folder_heads: None,
            }))
        );

        let Some(body_snap) = report.nodes.get(&NodeId::from("body")) else {
            panic!("missing body snapshot");
        };
        assert_eq!(body_snap.status, NodeRunStatus::RolledBack);
        assert!(worktrees.active_leases.lock().await.is_empty());

        Ok(())
    }

    #[tokio::test]
    async fn declared_loop_member_without_loopback_reruns_each_round() -> TestResult {
        use flow_contracts::FlowNodeUiMeta;

        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let log: Arc<Mutex<Vec<(NodeId, u32)>>> = Arc::new(Mutex::new(Vec::new()));
        let log_clone = Arc::clone(&log);

        let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _log_tx, _cancel| {
            let log = Arc::clone(&log_clone);
            async move {
                log.lock().await.push((req.node_id.clone(), req.iteration));
                let json =
                    (req.node_id.as_str() == "body").then(|| json!({ "done": req.iteration >= 2 }));
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage::default(),
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: json,
                    stdout_text: format!("{}-{}", req.node_id, req.iteration),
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
                worktree_driver: worktrees,
                asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                harness_adapter: harness,
                event_sink: Arc::new(NoopEventSink),
            },
        );

        let policy = LoopPolicy {
            max_iterations: nz(4),
            max_duration_ms: None,
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: vec![DataPredicate::JsonPointerTruthy {
                port: PortId::from(ports::LOOP_FEEDBACK),
                pointer: "/done".to_owned(),
            }],
            exit_when: None,
        };
        let mut loop_node = make_node("loop_ctrl", NodeKind::LoopController { policy });
        loop_node.ui_meta = Some(FlowNodeUiMeta {
            loop_member_ids: Some(vec![NodeId::from("body"), NodeId::from("side_member")]),
            ..Default::default()
        });
        let mut body = make_harness("body");
        body.ui_meta = Some(FlowNodeUiMeta {
            parent_loop_id: Some(NodeId::from("loop_ctrl")),
            ..Default::default()
        });
        let mut side = make_harness("side_member");
        side.ui_meta = Some(FlowNodeUiMeta {
            parent_loop_id: Some(NodeId::from("loop_ctrl")),
            ..Default::default()
        });

        let graph = FlowGraph {
            id: FlowId::from("loop-side-member"),
            name: "Loop Side Member".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                loop_node,
                body,
                side,
                make_harness("post"),
            ],
            edges: vec![
                make_edge(
                    "e_in",
                    "input_ws",
                    ports::INPUT_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_ws",
                    "input_ws",
                    ports::INPUT_OUT,
                    "body",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_cont_body",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "body",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_cont_side",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "side_member",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_body_side",
                    "body",
                    ports::HARNESS_OUT_TEXT,
                    "side_member",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_back",
                    "body",
                    ports::HARNESS_OUT_RESULT,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
                make_edge(
                    "e_exit",
                    "loop_ctrl",
                    ports::LOOP_EXIT,
                    "post",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_post_ws",
                    "body",
                    ports::HARNESS_OUT_WORKSPACE,
                    "post",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
            ],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-side"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;
        assert_eq!(report.status, RunStatus::Succeeded);

        let entries = log.lock().await;
        let side_iters: Vec<u32> = entries
            .iter()
            .filter(|(n, _)| n.as_str() == "side_member")
            .map(|(_, i)| *i)
            .collect();
        let post_iters: Vec<u32> = entries
            .iter()
            .filter(|(n, _)| n.as_str() == "post")
            .map(|(_, i)| *i)
            .collect();
        assert_eq!(
            side_iters,
            vec![1, 2],
            "non-feedback member must rerun every round: {entries:?}"
        );
        assert_eq!(
            post_iters,
            vec![1],
            "post-loop node must run once after loop exit: {entries:?}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn worktree_reuse_tracks_base_commit_and_reacquires_on_commit_change() -> TestResult {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        // On round 3, upstream emits a snapshot with an earlier hidden_ref (".../iter_1", NOT
        // ending with "/iter_3") and a commit different from round 2's, simulating a rollback.
        worktrees.checkpoint_overrides.lock().await.insert(
            "refs/flows/run-base-reuse/up/iter_3".to_owned(),
            (
                "sha:refs/flows/run-base-reuse/up/iter_1".to_owned(),
                "refs/flows/run-base-reuse/up/iter_1".to_owned(),
            ),
        );

        let harness = Arc::new(ScriptedHarnessAdapter::new(
            move |_req, _log_tx, _cancel| async move {
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage::default(),
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: Some(json!({ "ok": false })),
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
                worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                harness_adapter: harness,
                event_sink: Arc::new(NoopEventSink),
            },
        );

        let policy = LoopPolicy {
            max_iterations: nz(3),
            max_duration_ms: None,
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: Vec::new(),
            exit_when: None,
        };
        let graph = FlowGraph {
            id: FlowId::from("base-reuse"),
            name: "Base Commit Reuse".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                make_node("loop_ctrl", NodeKind::LoopController { policy }),
                make_harness("up"),
                make_harness("down"),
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
                    "input_ws",
                    ports::INPUT_OUT,
                    "up",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e3",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "up",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e4",
                    "up",
                    ports::HARNESS_OUT_WORKSPACE,
                    "down",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e5",
                    "down",
                    ports::HARNESS_OUT_RESULT,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
            ],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-base-reuse"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;
        assert_eq!(report.status, RunStatus::Succeeded);

        let acquires = worktrees.acquires.lock().await;
        let up_reuses: Vec<bool> = acquires
            .iter()
            .filter(|a| a.node_id.as_str() == "up")
            .map(|a| a.exclusive_handoff)
            .collect();
        let down_reuses: Vec<bool> = acquires
            .iter()
            .filter(|a| a.node_id.as_str() == "down")
            .map(|a| a.exclusive_handoff)
            .collect();
        // From round 2 `up` starts from what `down` left, a new base commit every round.
        assert_eq!(up_reuses, vec![false, false, false]);
        assert_eq!(down_reuses, vec![false, false, false]);
        Ok(())
    }

    /// `input_ws -> loop_ctrl -> a -> b -> router -> loop_ctrl`, the loop feeding back JSON.
    /// With `a_takes_input`, `a` also takes the input's workspace directly; without it `a` gets
    /// a workspace only from the loop's first pass.
    fn two_writer_loop_graph(root: &Path, a_takes_input: bool) -> FlowGraph {
        let policy = LoopPolicy {
            max_iterations: nz(3),
            max_duration_ms: None,
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: Vec::new(),
            exit_when: None,
        };
        let fwd = EdgeKind::Forward;
        let mut edges = vec![
            make_edge(
                "e_in",
                "input_ws",
                ports::INPUT_OUT,
                "loop_ctrl",
                ports::LOOP_IN,
                fwd,
            ),
            make_edge(
                "e_cont",
                "loop_ctrl",
                ports::LOOP_CONTINUE,
                "a",
                ports::HARNESS_IN_FEEDBACK,
                fwd,
            ),
            make_edge(
                "e_ab",
                "a",
                ports::HARNESS_OUT_WORKSPACE,
                "b",
                ports::HARNESS_IN_WORKSPACE,
                fwd,
            ),
            make_edge(
                "e_br",
                "b",
                ports::HARNESS_OUT_RESULT,
                "router",
                ports::ROUTER_IN,
                fwd,
            ),
            make_edge(
                "e_back",
                "router",
                ports::ROUTER_OUT,
                "loop_ctrl",
                ports::LOOP_FEEDBACK,
                EdgeKind::LoopBack,
            ),
        ];
        if a_takes_input {
            edges.push(make_edge(
                "e_ws",
                "input_ws",
                ports::INPUT_OUT,
                "a",
                ports::HARNESS_IN_WORKSPACE,
                fwd,
            ));
        }
        let input = NodeKind::Input {
            value: FlowValue::Workspace(base_workspace_snapshot(root)),
        };
        let router = NodeKind::Router {
            route_field: None,
            routes: Vec::new(),
        };
        FlowGraph {
            id: FlowId::from("two-writer-loop"),
            name: "Two writers in a loop".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node("input_ws", input),
                make_node("loop_ctrl", NodeKind::LoopController { policy }),
                make_harness("a"),
                make_harness("b"),
                make_node("router", router),
            ],
            edges,
            ui_meta: None,
        }
    }

    #[tokio::test]
    async fn each_pass_of_a_two_writer_loop_starts_from_what_the_last_writer_left() -> TestResult {
        for a_takes_input in [true, false] {
            let tmp = TempDir::new()?;
            let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
            let runs: Arc<Mutex<Vec<(NodeId, u32)>>> = Arc::new(Mutex::new(Vec::new()));
            let seen = Arc::clone(&runs);
            let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _, _| {
                let seen = Arc::clone(&seen);
                async move {
                    seen.lock().await.push((req.node_id.clone(), req.iteration));
                    Ok(ok_outcome(json!({ "ok": true })))
                }
            }));
            let coordinator = FlowCoordinator::new(
                CoordinatorConfig::default(),
                CoordinatorServices {
                    worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                    asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                    harness_adapter: harness,
                    event_sink: Arc::new(NoopEventSink),
                },
            );
            let report = coordinator
                .execute_flow(
                    RunId::from("run-carry"),
                    WorkspacePaths::of(tmp.path()),
                    two_writer_loop_graph(tmp.path(), a_takes_input),
                    CancellationToken::new(),
                )
                .await?;
            assert_eq!(report.status, RunStatus::Succeeded, "{a_takes_input}");

            let acquires = worktrees.acquires.lock().await;
            let bases = |node: &str| -> Vec<String> {
                let of_node = acquires.iter().filter(|c| c.node_id.as_str() == node);
                of_node.map(|c| c.base_ref.clone()).collect()
            };
            let refs = |node: &str, iters: &[u32]| -> Vec<String> {
                let iters = iters.iter();
                iters
                    .map(|i| format!("refs/flows/run-carry/{node}/iter_{i}"))
                    .collect()
            };
            let mut want_a = vec!["refs/heads/main".to_owned()];
            want_a.extend(refs("b", &[1, 2]));
            assert_eq!(bases("a"), want_a, "{a_takes_input}");
            assert_eq!(bases("b"), refs("a", &[1, 2, 3]), "{a_takes_input}");
            drop(acquires);
            let a_runs: Vec<u32> = (runs.lock().await.iter())
                .filter(|(n, _)| n.as_str() == "a")
                .map(|(_, i)| *i)
                .collect();
            assert_eq!(a_runs, vec![1, 2, 3], "{a_takes_input}");
            let loop_snap = report.nodes.get(&NodeId::from("loop_ctrl")).ok_or("loop")?;
            assert_eq!(
                loop_snap.break_reason,
                Some(BreakReason::MaxIterationsReached)
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn loop_exit_when_evaluates_only_at_end_of_round_after_body_nodes_finish() -> TestResult {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());

        let harness = Arc::new(ScriptedHarnessAdapter::new(
            |req, _log_tx, _cancel| async move {
                tokio::fs::write(&req.log_file, "ok\n").await?;
                let payload = if req.node_id.as_str() == "step_a" {
                    serde_json::json!({ "verdict": "approved" })
                } else {
                    serde_json::json!({ "finalized": true })
                };
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage {
                        input_tokens: 4,
                        output_tokens: 4,
                    },
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: Some(payload),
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
                event_sink: sink,
            },
        );

        let graph = FlowGraph {
            id: FlowId::from("loop-exit-when"),
            name: "Loop exit_when".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node("start", NodeKind::Start {}),
                make_node(
                    "loop_ctrl",
                    NodeKind::LoopController {
                        policy: LoopPolicy {
                            max_iterations: nz(4),
                            max_duration_ms: None,
                            max_loop_tokens: None,
                            max_run_tokens: None,
                            break_on_quota_warning: false,
                            until_data: Vec::new(),
                            exit_when: Some("output.verdict == 'approved'".to_owned()),
                        },
                    },
                ),
                make_harness("step_a"),
                make_harness("step_b"),
                make_harness("after_loop"),
                make_node("end", NodeKind::End {}),
            ],
            edges: vec![
                make_edge(
                    "e_in",
                    "start",
                    ports::START_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_cont",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "step_a",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_ab",
                    "step_a",
                    ports::HARNESS_OUT_RESULT,
                    "step_b",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_back_a",
                    "step_a",
                    ports::HARNESS_OUT_RESULT,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
                make_edge(
                    "e_exit",
                    "loop_ctrl",
                    ports::LOOP_EXIT,
                    "after_loop",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
            ],
            ui_meta: None,
        };

        let report = coordinator
            .execute_flow(
                RunId::from("run-loop-exit-when"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);
        let loop_snap = report
            .nodes
            .get(&NodeId::from("loop_ctrl"))
            .ok_or("missing loop_ctrl")?;
        assert_eq!(loop_snap.iteration, 1);
        assert_eq!(
            loop_snap.break_reason,
            Some(BreakReason::DataConditionMet { predicate_index: 0 })
        );
        assert_eq!(
            report
                .nodes
                .get(&NodeId::from("step_b"))
                .map(|s| (s.status, s.iteration)),
            Some((NodeRunStatus::Succeeded, 1))
        );
        assert_eq!(
            report
                .nodes
                .get(&NodeId::from("after_loop"))
                .map(|s| s.status),
            Some(NodeRunStatus::Succeeded)
        );
        Ok(())
    }

    /// A loop whose loop-back asks a condition ends as met in the first round that holds it
    /// back, in round 1 or in round 2, and hands on that round's answer, not the loop's input.
    #[tokio::test]
    async fn a_loop_ends_as_met_in_the_round_its_conditional_loop_back_holds_back() -> TestResult {
        for open_rounds in [0_usize, 1] {
            let tmp = TempDir::new()?;
            let calls = Arc::new(AtomicUsize::new(0));
            let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _, _| {
                let round = calls.fetch_add(1, Ordering::SeqCst);
                async move {
                    tokio::fs::write(&req.log_file, "ok\n").await?;
                    Ok(HarnessOutcome {
                        exit_code: 0,
                        token_usage: TokenUsage::default(),
                        quota_status: QuotaStatus::Healthy,
                        stdout_json: Some(json!({ "open": round < open_rounds, "round": round })),
                        stdout_text: "ok".to_owned(),
                        captured_files: Vec::new(),
                    })
                }
            }));
            let coordinator = FlowCoordinator::new(
                CoordinatorConfig::default(),
                CoordinatorServices {
                    worktree_driver: Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf())),
                    asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                    harness_adapter: harness,
                    event_sink: Arc::new(NoopEventSink),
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
            let mut back = make_edge(
                "e_back",
                "step_a",
                ports::HARNESS_OUT_RESULT,
                "loop_ctrl",
                ports::LOOP_FEEDBACK,
                EdgeKind::LoopBack,
            );
            back.when = Some("output.open == true".to_owned());
            let graph = FlowGraph {
                id: FlowId::from("conditional-loop-back"),
                name: "Conditional loop-back".to_owned(),
                description: String::new(),
                nodes: vec![
                    make_node("start", NodeKind::Start {}),
                    make_node("loop_ctrl", NodeKind::LoopController { policy }),
                    make_harness("step_a"),
                    make_harness("after_loop"),
                ],
                edges: vec![
                    make_edge(
                        "e_in",
                        "start",
                        ports::START_OUT,
                        "loop_ctrl",
                        ports::LOOP_IN,
                        EdgeKind::Forward,
                    ),
                    make_edge(
                        "e_cont",
                        "loop_ctrl",
                        ports::LOOP_CONTINUE,
                        "step_a",
                        ports::HARNESS_IN_FEEDBACK,
                        EdgeKind::Forward,
                    ),
                    back,
                    make_edge(
                        "e_exit",
                        "loop_ctrl",
                        ports::LOOP_EXIT,
                        "after_loop",
                        ports::HARNESS_IN_FEEDBACK,
                        EdgeKind::Forward,
                    ),
                ],
                ui_meta: None,
            };
            let run = RunId::from("run-conditional-loop-back");
            let (ws, cancel) = (WorkspacePaths::of(tmp.path()), CancellationToken::new());
            let report = coordinator.execute_flow(run, ws, graph, cancel).await?;
            assert_eq!(report.status, RunStatus::Succeeded);
            let node = |id: &str| report.nodes.get(&NodeId::from(id)).ok_or("missing node");
            let (looped, step_a) = (node("loop_ctrl")?, node("step_a")?);
            let rounds = u32::try_from(open_rounds + 1)?;
            assert_eq!((looped.iteration, step_a.iteration), (rounds, rounds));
            assert_eq!(
                looped.break_reason,
                Some(BreakReason::DataConditionMet { predicate_index: 0 })
            );
            let port = |p: &str| PortId::from(p);
            assert_eq!(
                looped.outputs.get(&port(ports::LOOP_EXIT)),
                step_a.outputs.get(&port(ports::HARNESS_OUT_RESULT))
            );
            assert_eq!(node("after_loop")?.status, NodeRunStatus::Succeeded);
        }
        Ok(())
    }

    /// A coordinator whose every node answers `text`, and `json` on its `result` port.
    fn answering_coordinator(
        tmp: &Path,
        text: &str,
        json: Option<serde_json::Value>,
    ) -> FlowCoordinator {
        let text = text.to_owned();
        let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _, _| {
            let (text, json) = (text.clone(), json.clone());
            async move {
                tokio::fs::write(&req.log_file, "ok\n").await?;
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage::default(),
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: json,
                    stdout_text: text,
                    captured_files: Vec::new(),
                })
            }
        }));
        FlowCoordinator::new(
            CoordinatorConfig::default(),
            CoordinatorServices {
                worktree_driver: Arc::new(MockWorktreeDriver::new(tmp.to_path_buf())),
                asset_store: Arc::new(MockAssetStore::new(tmp.join("cas"))),
                harness_adapter: harness,
                event_sink: Arc::new(NoopEventSink),
            },
        )
    }

    #[tokio::test]
    async fn loop_exit_when_approved_ends_on_a_checker_that_approves() -> TestResult {
        let envelope = json!({"type": "result", "result": "approved\nAll tests pass."});
        for (text, json, rounds, reason) in [
            (
                "approved\nAll tests pass.",
                None,
                1,
                BreakReason::DataConditionMet { predicate_index: 0 },
            ),
            (
                "approved\nAll tests pass.",
                Some(envelope.clone()),
                1,
                BreakReason::DataConditionMet { predicate_index: 0 },
            ),
            (
                "rejected: the login test fails",
                None,
                3,
                BreakReason::MaxIterationsReached,
            ),
            (
                "**Approved**",
                None,
                1,
                BreakReason::DataConditionMet { predicate_index: 0 },
            ),
            (
                "Ok, but the login test fails",
                None,
                3,
                BreakReason::MaxIterationsReached,
            ),
            // A Codex reviewer's note comes before its verdict (FINDINGS #29).
            (
                "I\u{2019}ll inspect the Git changes and check the HTML.\napproved\n\n### Evidence",
                None,
                1,
                BreakReason::DataConditionMet { predicate_index: 0 },
            ),
            (
                "",
                Some(envelope.clone()),
                3,
                BreakReason::MaxIterationsReached,
            ),
        ] {
            let tmp = TempDir::new()?;
            let graph = FlowGraph {
                id: FlowId::from("loop-approved"),
                name: "Loop approved".to_owned(),
                description: String::new(),
                nodes: vec![
                    make_node("start", NodeKind::Start {}),
                    make_node(
                        "loop_ctrl",
                        NodeKind::LoopController {
                            policy: LoopPolicy {
                                max_iterations: nz(3),
                                max_duration_ms: None,
                                max_loop_tokens: None,
                                max_run_tokens: None,
                                break_on_quota_warning: false,
                                until_data: Vec::new(),
                                exit_when: Some("approved == true".to_owned()),
                            },
                        },
                    ),
                    make_harness("check"),
                    make_node("end", NodeKind::End {}),
                ],
                edges: vec![
                    make_edge(
                        "e_in",
                        "start",
                        ports::START_OUT,
                        "loop_ctrl",
                        ports::LOOP_IN,
                        EdgeKind::Forward,
                    ),
                    make_edge(
                        "e_cont",
                        "loop_ctrl",
                        ports::LOOP_CONTINUE,
                        "check",
                        ports::HARNESS_IN_FEEDBACK,
                        EdgeKind::Forward,
                    ),
                    make_edge(
                        "e_back",
                        "check",
                        ports::HARNESS_OUT_TEXT,
                        "loop_ctrl",
                        ports::LOOP_FEEDBACK,
                        EdgeKind::LoopBack,
                    ),
                ],
                ui_meta: None,
            };
            let report = answering_coordinator(tmp.path(), text, json.clone())
                .execute_flow(
                    RunId::from("run-loop-approved"),
                    WorkspacePaths::of(tmp.path()),
                    graph,
                    CancellationToken::new(),
                )
                .await?;
            let snap = report
                .nodes
                .get(&NodeId::from("loop_ctrl"))
                .ok_or("missing loop_ctrl")?;
            assert_eq!(
                (snap.iteration, snap.break_reason.clone()),
                (rounds, Some(reason)),
                "{text:?} / {json:?}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn router_when_approved_takes_its_route() -> TestResult {
        let tmp = TempDir::new()?;
        let envelope = json!({"type": "result", "result": "approved"});
        let coordinator = answering_coordinator(tmp.path(), "approved\nShip it.", Some(envelope));
        let mut ship = make_edge(
            "e_ship",
            "check",
            ports::HARNESS_OUT_RESULT,
            "ship",
            ports::HARNESS_IN_FEEDBACK,
            EdgeKind::Forward,
        );
        ship.when = Some("approved == true".to_owned());
        let mut fix = make_edge(
            "e_fix",
            "check",
            ports::HARNESS_OUT_RESULT,
            "fix",
            ports::HARNESS_IN_FEEDBACK,
            EdgeKind::Forward,
        );
        fix.is_default = Some(true);
        let graph = FlowGraph {
            id: FlowId::from("router-approved"),
            name: "Router approved".to_owned(),
            description: String::new(),
            nodes: vec![
                make_harness("check"),
                make_harness("ship"),
                make_harness("fix"),
            ],
            edges: vec![ship, fix],
            ui_meta: None,
        };
        let report = coordinator
            .execute_flow(
                RunId::from("run-router-approved"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;
        let status = |id: &str| report.nodes.get(&NodeId::from(id)).map(|s| s.status);
        assert_eq!(
            (status("ship"), status("fix")),
            (Some(NodeRunStatus::Succeeded), Some(NodeRunStatus::Skipped))
        );
        Ok(())
    }

    #[tokio::test]
    async fn loop_with_two_checkers_ends_only_when_both_approve_and_passes_both_feedbacks()
    -> TestResult {
        use std::sync::Mutex;

        let build_graph = |with_dev_ws_loopback: bool| {
            let mut edges = vec![
                make_edge(
                    "e_in",
                    "start",
                    ports::START_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_cont",
                    "loop_ctrl",
                    ports::LOOP_CONTINUE,
                    "dev",
                    ports::HARNESS_IN_FEEDBACK,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_dev_a",
                    "dev",
                    ports::HARNESS_OUT_TEXT,
                    "check_a",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_dev_b",
                    "dev",
                    ports::HARNESS_OUT_TEXT,
                    "check_b",
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e_back_a",
                    "check_a",
                    ports::HARNESS_OUT_TEXT,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
                make_edge(
                    "e_back_b",
                    "check_b",
                    ports::HARNESS_OUT_TEXT,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ),
            ];
            if with_dev_ws_loopback {
                edges.push(make_edge(
                    "e_back_ws",
                    "dev",
                    ports::HARNESS_OUT_WORKSPACE,
                    "loop_ctrl",
                    ports::LOOP_FEEDBACK,
                    EdgeKind::LoopBack,
                ));
            }
            FlowGraph {
                id: FlowId::from("two-checkers"),
                name: "Two checkers".to_owned(),
                description: String::new(),
                nodes: vec![
                    make_node("start", NodeKind::Start {}),
                    make_node(
                        "loop_ctrl",
                        NodeKind::LoopController {
                            policy: LoopPolicy {
                                max_iterations: nz(3),
                                max_duration_ms: None,
                                max_loop_tokens: None,
                                max_run_tokens: None,
                                break_on_quota_warning: false,
                                until_data: Vec::new(),
                                exit_when: Some("approved == true".to_owned()),
                            },
                        },
                    ),
                    {
                        let mut dev = make_harness("dev");
                        if let NodeKind::Harness {
                            args_template,
                            prompt_template,
                            ..
                        } = &mut dev.kind
                        {
                            *args_template = vec!["--json".to_owned(), "{{prompt}}".to_owned()];
                            *prompt_template = "work: {{feedback}}".to_owned();
                        }
                        dev
                    },
                    make_harness("check_a"),
                    make_harness("check_b"),
                    make_node("end", NodeKind::End {}),
                ],
                edges,
                ui_meta: None,
            }
        };

        // Case 1: check_a rejects in round 1 while check_b (later edge) approves; round 2 gets
        // both feedbacks and ends when both approve.
        // Case 2: check_a rejects every round while check_b (later edge) approves every round;
        // loop runs all 3 rounds and breaks on MaxIterationsReached.
        // Case 3: dev also has a workspace LoopBack edge; both checkers approve in round 1 and
        // dev's non-approval text does not block DataConditionMet.
        for (reject_a_rounds, with_ws, want_rounds, want_reason) in [
            (
                1_u32,
                false,
                2_u32,
                BreakReason::DataConditionMet { predicate_index: 0 },
            ),
            (3_u32, false, 3_u32, BreakReason::MaxIterationsReached),
            (
                0_u32,
                true,
                1_u32,
                BreakReason::DataConditionMet { predicate_index: 0 },
            ),
        ] {
            let tmp = TempDir::new()?;
            let dev_prompts: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
            let dev_prompts_ref = Arc::clone(&dev_prompts);
            let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _, _| {
                let dev_prompts = Arc::clone(&dev_prompts_ref);
                async move {
                    tokio::fs::write(&req.log_file, "ok\n").await?;
                    let text = match req.node_id.as_str() {
                        "dev" => {
                            if let Ok(mut guard) = dev_prompts.lock() {
                                guard.push(req.command_line.args.join(" "));
                            }
                            "built".to_owned()
                        }
                        "check_a" => {
                            if req.iteration <= reject_a_rounds {
                                "rejected: FIND-A1 missing unit tests".to_owned()
                            } else {
                                "approved\nTests pass.".to_owned()
                            }
                        }
                        "check_b" => "approved\nFIND-B1 security ok".to_owned(),
                        _ => "ok".to_owned(),
                    };
                    Ok(HarnessOutcome {
                        exit_code: 0,
                        token_usage: TokenUsage::default(),
                        quota_status: QuotaStatus::Healthy,
                        stdout_json: None,
                        stdout_text: text,
                        captured_files: Vec::new(),
                    })
                }
            }));
            let coordinator = FlowCoordinator::new(
                CoordinatorConfig::default(),
                CoordinatorServices {
                    worktree_driver: Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf())),
                    asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                    harness_adapter: harness,
                    event_sink: Arc::new(NoopEventSink),
                },
            );
            let report = coordinator
                .execute_flow(
                    RunId::from("run-two-checkers"),
                    WorkspacePaths::of(tmp.path()),
                    build_graph(with_ws),
                    CancellationToken::new(),
                )
                .await?;
            let snap = report
                .nodes
                .get(&NodeId::from("loop_ctrl"))
                .ok_or("missing loop_ctrl")?;
            assert_eq!(
                (snap.iteration, snap.break_reason.clone()),
                (want_rounds, Some(want_reason)),
                "reject_a_rounds={reject_a_rounds} with_ws={with_ws}"
            );
            if reject_a_rounds == 1 {
                let prompts = dev_prompts.lock().map_err(|_| "lock poisoned")?.clone();
                assert_eq!(prompts.len(), 2, "expected 2 dev rounds: {prompts:?}");
                assert!(
                    prompts[1].contains("FIND-A1") && prompts[1].contains("FIND-B1"),
                    "round 2 dev feedback should include both checkers: {}",
                    prompts[1]
                );
            }
        }
        Ok(())
    }
}
