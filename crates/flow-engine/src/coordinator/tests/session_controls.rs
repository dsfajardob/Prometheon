#[cfg(test)]
mod cases {
    use std::{
        collections::{BTreeMap, BTreeSet},
        num::NonZeroU32,
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };

    use async_trait::async_trait;
    use flow_contracts::{
        BreakReason, ContractError, ContractResult, DataPredicate, EdgeKind, FlowGraph, FlowId,
        FlowValue, GitSnapshot, HarnessAdapter, HarnessOutcome, HarnessRequest, LibraryItemId,
        LoopPolicy, NodeExecutionRequest, NodeExecutionResult, NodeExecutionSnapshot, NodeExecutor,
        NodeId, NodeKind, NodeRunStatus, PortId, QuotaStatus, RunEvent, RunEventSink, RunId,
        RunResultBranch, RunStatus, SessionId, TokenUsage, WorkspacePaths, WorktreeDriver, ports,
        session_runtime::{CutRunReason, LimitKind, NodeContinuationMode, SessionGuardLimits},
        traits::{ExecutionPermit, ExecutionPermitPool, ExecutionPermitRequest},
    };
    use serde_json::json;
    use tempfile::TempDir;
    use tokio::sync::{Mutex, Semaphore, mpsc, watch};
    use tokio_util::sync::CancellationToken;

    use super::super::harness::*;
    use crate::{
        branch_gate::QueueWaits,
        coordinator::{
            CoordinatorConfig, CoordinatorServices, CutDetails, CutNode, CutRunProbe,
            FlowCoordinator, NodePermitFacts, NoopEventSink, PermitGatedHarness, RunCheckpoint,
            RunControls, RunEnd,
        },
        session_engine::recovery::CONTINUATION_PORT,
    };

    // -----------------------------------------------------------------------
    // Session run controls: pause-drain, stop now and guard limits
    // -----------------------------------------------------------------------

    /// Each node reports that it started, then waits for a release permit (and spends
    /// `tokens`) or for its cancellation.
    fn waiting_harness(
        started: mpsc::UnboundedSender<NodeId>,
        release: Arc<Semaphore>,
        tokens: u64,
    ) -> Arc<ScriptedHarnessAdapter> {
        Arc::new(ScriptedHarnessAdapter::new(move |req, _, cancel| {
            let (started, release) = (started.clone(), Arc::clone(&release));
            async move {
                let _ = started.send(req.node_id.clone());
                tokio::select! {
                    () = cancel.cancelled() => Err(ContractError::Cancelled),
                    permit = release.acquire_owned() => {
                        permit.map_err(|e| ContractError::Other(e.to_string()))?.forget();
                        Ok(HarnessOutcome {
                            exit_code: 0,
                            token_usage: TokenUsage { input_tokens: tokens, output_tokens: 0 },
                            quota_status: QuotaStatus::Healthy,
                            stdout_json: None,
                            stdout_text: String::new(),
                            captured_files: Vec::new(),
                        })
                    }
                }
            }
        }))
    }

    /// `a` and `c` both start from the workspace; `b` follows `a`.
    fn session_setup(
        tmp: &Path,
        harness: Arc<dyn HarnessAdapter>,
        max_concurrency: usize,
    ) -> (FlowCoordinator, FlowGraph) {
        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::new(MockWorktreeDriver::new(tmp.to_path_buf())),
                asset_store: Arc::new(MockAssetStore::new(tmp.join("cas"))),
                harness_adapter: harness,
                event_sink: Arc::new(NoopEventSink),
            },
        );
        let ws = |id: &str, from: &str, port: &str, to: &str| {
            make_edge(
                id,
                from,
                port,
                to,
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            )
        };
        let graph = FlowGraph {
            id: FlowId::from("session-run"),
            name: "Session Run".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp)),
                    },
                ),
                make_harness("a"),
                make_harness("b"),
                make_harness("c"),
            ],
            edges: vec![
                ws("e_a", "input_ws", ports::INPUT_OUT, "a"),
                ws("e_c", "input_ws", ports::INPUT_OUT, "c"),
                ws("e_b", "a", ports::HARNESS_OUT_WORKSPACE, "b"),
            ],
            ui_meta: None,
        };
        (coordinator, graph)
    }

    fn controls(limits: SessionGuardLimits, probe: Option<Arc<dyn CutRunProbe>>) -> RunControls {
        RunControls {
            session_id: SessionId::new("ses_1"),
            stop_now: CancellationToken::new(),
            pause_drain: CancellationToken::new(),
            guard_limits: limits,
            cut_probe: probe,
            breakpoints: None,
        }
    }

    struct FakeProbe {
        seen: Mutex<Vec<CutNode>>,
    }

    #[async_trait]
    impl CutRunProbe for FakeProbe {
        async fn cut_details(&self, node: &CutNode) -> CutDetails {
            self.seen.lock().await.push(node.clone());
            CutDetails {
                cli_session_id: Some(format!("cli-{}", node.node_id)),
                patch_asset_hash: None,
            }
        }
    }

    #[tokio::test]
    async fn pause_drain_lets_the_running_node_finish_and_starts_nothing_new() -> TestResult {
        let tmp = TempDir::new()?;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let release = Arc::new(Semaphore::new(0));
        let harness = waiting_harness(tx, Arc::clone(&release), 7);
        // One slot: the second root node waits for it and is held back by the drain.
        let (coordinator, graph) = session_setup(tmp.path(), harness, 1);
        let ctl = controls(SessionGuardLimits::default(), None);
        let drain = ctl.pause_drain.clone();
        let trigger = tokio::spawn(async move {
            let first = rx.recv().await;
            drain.cancel();
            tokio::time::sleep(Duration::from_millis(30)).await;
            release.add_permits(8);
            (first, rx)
        });
        let end = coordinator
            .execute_session_run(
                RunId::from("run-drain"),
                WorkspacePaths::of(tmp.path()),
                graph,
                &ctl,
            )
            .await?;
        let (first, mut rx) = trigger.await?;
        let first = first.ok_or("no node started")?;
        assert!(rx.try_recv().is_err(), "a node started after the pause");
        let RunEnd::Drained {
            nodes,
            total_tokens,
            limit,
        } = end
        else {
            panic!("expected a drained run, got {end:?}");
        };
        assert_eq!((total_tokens.total(), limit), (7, None));
        for (id, node) in &nodes {
            let want = if id == &first {
                NodeRunStatus::Succeeded
            } else if id.as_str() == "input_ws" {
                continue;
            } else {
                NodeRunStatus::Pending
            };
            assert_eq!(node.status, want, "{id}");
        }
        Ok(())
    }

    /// One place in the daemon-wide line for the whole run.
    struct OnePlacePool(Arc<Semaphore>);

    #[async_trait]
    impl ExecutionPermitPool for OnePlacePool {
        async fn acquire(&self, req: ExecutionPermitRequest) -> ContractResult<ExecutionPermit> {
            let place = Arc::clone(&self.0)
                .acquire_owned()
                .await
                .map_err(|e| ContractError::Other(e.to_string()))?;
            Ok(ExecutionPermit::granted(req.lane, Duration::ZERO, place))
        }
    }

    #[tokio::test]
    async fn pause_drain_takes_a_node_waiting_in_line_out_and_it_never_starts() -> TestResult {
        let tmp = TempDir::new()?;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let release = Arc::new(Semaphore::new(0));
        let waits = Arc::new(QueueWaits::default());
        // Both roots get a branch, but only one gets the daemon's single place.
        let harness = Arc::new(PermitGatedHarness {
            inner: waiting_harness(tx, Arc::clone(&release), 7),
            pool: Arc::new(OnePlacePool(Arc::new(Semaphore::new(1)))),
            session_id: None,
            top_session_id: None,
            bypass: None,
            nodes: BTreeMap::new(),
            waits: Arc::clone(&waits),
        });
        let (coordinator, graph) = session_setup(tmp.path(), harness, 2);
        let coordinator = coordinator.with_queue_waits(waits);
        let ctl = controls(SessionGuardLimits::default(), None);
        let drain = ctl.pause_drain.clone();
        let trigger = tokio::spawn(async move {
            let first = rx.recv().await;
            drain.cancel();
            tokio::time::sleep(Duration::from_millis(30)).await;
            // The first node finishes and gives its place back: nobody in line takes it.
            release.add_permits(8);
            (first, rx)
        });
        let end = coordinator
            .execute_session_run(
                RunId::from("run-drain-line"),
                WorkspacePaths::of(tmp.path()),
                graph,
                &ctl,
            )
            .await?;
        let (first, mut rx) = trigger.await?;
        let first = first.ok_or("no node started")?;
        assert!(
            rx.try_recv().is_err(),
            "a node waiting in line started after the pause"
        );
        let RunEnd::Drained { nodes, .. } = end else {
            panic!("expected a drained run, got {end:?}");
        };
        for (id, node) in nodes.iter().filter(|(id, _)| id.as_str() != "input_ws") {
            let want = if id == &first {
                NodeRunStatus::Succeeded
            } else {
                NodeRunStatus::Pending
            };
            assert_eq!(node.status, want, "{id}");
        }
        Ok(())
    }

    /// A flow step's child as the daemon's runner reports it: its head in the folder the step
    /// was handed. With `drain` the parent's pause comes first and the child settles paused.
    struct ChildRunner {
        drain: Option<CancellationToken>,
    }

    #[async_trait]
    impl flow_contracts::SubFlowRunner for ChildRunner {
        async fn run_subflow(
            &self,
            req: flow_contracts::SubFlowRunRequest,
            _: CancellationToken,
        ) -> ContractResult<flow_contracts::SubFlowRunOutcome> {
            let (_, handed) = (req.workspace_inputs.first()).ok_or(ContractError::Cancelled)?;
            let head = GitSnapshot {
                commit_sha: "child_head".to_owned(),
                ..handed.clone()
            };
            if let Some(drain) = &self.drain {
                drain.cancel();
            }
            let status = match self.drain {
                Some(_) => flow_contracts::SessionStatus::Paused,
                None => flow_contracts::SessionStatus::Completed,
            };
            Ok(flow_contracts::SubFlowRunOutcome {
                child_session_id: SessionId::new("ses_child"),
                attempt: NonZeroU32::MIN,
                status,
                reason: None,
                outputs: BTreeMap::new(),
                heads: vec![head],
            })
        }
    }

    /// Hands each node its key, as the daemon does for a session's unit.
    struct Keyed(Arc<dyn NodeExecutor>);

    #[async_trait]
    impl NodeExecutor for Keyed {
        async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
            let scope = flow_contracts::RunKeyScope {
                session_id: SessionId::new("ses_1"),
                round: 1,
                turn_id: flow_contracts::TurnId("trn_1".to_owned()),
                card_id: None,
                revision: NonZeroU32::MIN,
            };
            let (node_id, iteration) = (req.node.id.clone(), req.iteration);
            let key = flow_contracts::RunKey {
                scope,
                node_id,
                iteration,
            };
            self.0.execute(req.with_run_key(Some(key))).await
        }
    }

    /// A flow step is one more executor: its child's head is published like an agent's work,
    /// and after the parent's pause the step waits to run again instead of being cut.
    #[tokio::test]
    async fn a_flow_step_publishes_its_child_head_or_waits_after_a_pause() -> TestResult {
        for paused in [false, true] {
            let tmp = TempDir::new()?;
            let waits = Arc::new(QueueWaits::default());
            let ctl = controls(SessionGuardLimits::default(), None);
            let runner = Arc::new(ChildRunner {
                drain: paused.then(|| ctl.pause_drain.clone()),
            });
            let step =
                crate::executors::SubFlowExecutor::new(runner).with_queue_waits(Arc::clone(&waits));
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
                    let step: Arc<dyn NodeExecutor> = Arc::new(Keyed(Arc::new(step)));
                    registry.register(crate::executors::NodeKindKey::SubFlow, step);
                },
            )
            .with_queue_waits(waits);
            let art = NodeKind::SubFlow {
                flow_id: FlowId::from("flw_art"),
                pinned_version: None,
                output_kind: flow_contracts::OutputKind::Code,
                input_template: None,
                given_bindings: None,
                folder_access: None,
                yolo: None,
                limits: None,
                skip_spec_if_card_is_spec: None,
            };
            let base = FlowValue::Workspace(base_workspace_snapshot(tmp.path()));
            let graph = FlowGraph {
                id: FlowId::from("parent"),
                name: "Parent".to_owned(),
                description: String::new(),
                nodes: vec![
                    make_node("input_ws", NodeKind::Input { value: base }),
                    make_node("art", art),
                ],
                edges: vec![make_edge(
                    "e_ws",
                    "input_ws",
                    ports::INPUT_OUT,
                    "art",
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                )],
                ui_meta: None,
            };
            let ws = WorkspacePaths::of(tmp.path());
            let run = RunId::from("run-step-0001");
            let end = coordinator
                .execute_session_run(run, ws, graph, &ctl)
                .await?;
            let art = NodeId::from("art");
            match end {
                RunEnd::Finished(report) if !paused => {
                    // A session's run publishes no branch (CHANGES-06B): the record names the
                    // child's head only, and the session puts it on its own branch.
                    let want = RunResultBranch {
                        node_id: art,
                        branch: String::new(),
                        commit: "child_head".to_owned(),
                        folder_id: None,
                    };
                    assert_eq!(report.result_branches, [want]);
                    assert_eq!(report.total_tokens, TokenUsage::default());
                }
                RunEnd::Drained { nodes, .. } if paused => {
                    let status = nodes.get(&art).map(|n| n.status);
                    assert_eq!(status, Some(NodeRunStatus::Pending));
                }
                other @ (RunEnd::Finished(_) | RunEnd::Drained { .. } | RunEnd::Cut { .. }) => {
                    panic!("paused {paused}: {other:?}")
                }
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn stop_now_cuts_running_nodes_into_resumable_records() -> TestResult {
        let tmp = TempDir::new()?;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let harness = waiting_harness(tx, Arc::new(Semaphore::new(0)), 0);
        let (coordinator, graph) = session_setup(tmp.path(), harness, 2);
        let probe = Arc::new(FakeProbe {
            seen: Mutex::new(Vec::new()),
        });
        let ctl = controls(
            SessionGuardLimits::default(),
            Some(Arc::clone(&probe) as Arc<dyn CutRunProbe>),
        );
        let stop = ctl.stop_now.clone();
        let trigger = tokio::spawn(async move {
            let _ = rx.recv().await;
            let _ = rx.recv().await;
            stop.cancel();
        });
        let end = coordinator
            .execute_session_run(
                RunId::from("run-stop"),
                WorkspacePaths::of(tmp.path()),
                graph,
                &ctl,
            )
            .await?;
        trigger.await?;
        let RunEnd::Cut {
            cut_runs, limit, ..
        } = end
        else {
            panic!("expected a cut run, got {end:?}");
        };
        assert_eq!(limit, None);
        let mut got: Vec<_> = cut_runs
            .iter()
            .map(|c| {
                (
                    c.node_id.as_str(),
                    c.session_id.0.as_str(),
                    c.attempt.get(),
                    c.cli_session_id.as_deref(),
                    c.cut_reason,
                )
            })
            .collect();
        got.sort_by_key(|row| row.0);
        assert_eq!(
            got,
            [
                ("a", "ses_1", 1, Some("cli-a"), CutRunReason::UserStop),
                ("c", "ses_1", 1, Some("cli-c"), CutRunReason::UserStop),
            ]
        );
        // The probe saw each cut node while its worktree was still leased.
        assert!(probe.seen.lock().await.iter().all(|n| n.worktree.is_some()));
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn guard_limits_cut_the_run_at_the_token_and_time_caps() -> TestResult {
        // (limits, nodes let finish once both roots run, limit reached, reasons of the cuts)
        let cases = [
            (
                SessionGuardLimits {
                    max_tokens: Some(15),
                    ..SessionGuardLimits::default()
                },
                1,
                LimitKind::TokenBudget,
                vec![CutRunReason::TokenBudget],
            ),
            (
                SessionGuardLimits {
                    max_duration_ms: Some(40),
                    ..SessionGuardLimits::default()
                },
                0,
                LimitKind::WallClock,
                vec![CutRunReason::Timeout, CutRunReason::Timeout],
            ),
        ];
        for (limits, permits, want_limit, want_cuts) in cases {
            let tmp = TempDir::new()?;
            let (tx, mut rx) = mpsc::unbounded_channel();
            let release = Arc::new(Semaphore::new(0));
            let harness = waiting_harness(tx, Arc::clone(&release), 15);
            let (coordinator, graph) = session_setup(tmp.path(), harness, 2);
            let ctl = controls(limits, None);
            tokio::spawn(async move {
                let _ = rx.recv().await;
                let _ = rx.recv().await;
                release.add_permits(permits);
            });
            let end = tokio::time::timeout(
                Duration::from_secs(5),
                coordinator.execute_session_run(
                    RunId::from("run-guard"),
                    WorkspacePaths::of(tmp.path()),
                    graph,
                    &ctl,
                ),
            )
            .await??;
            let RunEnd::Cut {
                cut_runs, limit, ..
            } = end
            else {
                panic!("expected a cut run, got {end:?}");
            };
            assert_eq!(limit, Some(want_limit));
            let reasons: Vec<_> = cut_runs.iter().map(|c| c.cut_reason).collect();
            assert_eq!(reasons, want_cuts, "{want_limit:?}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn checkpoint_resume_skips_finished_nodes_and_hands_cut_nodes_their_continuation()
    -> TestResult {
        let tmp = TempDir::new()?;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _, _| {
            let log = Arc::clone(&log);
            async move {
                let continuation = req.inputs.get(&PortId::from(CONTINUATION_PORT)).cloned();
                log.lock().await.push((req.node_id.clone(), continuation));
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage::default(),
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: None,
                    stdout_text: String::new(),
                    captured_files: Vec::new(),
                })
            }
        }));
        let (coordinator, graph) = session_setup(tmp.path(), harness, 2);
        let done = |id: &str, port: &str| NodeExecutionSnapshot {
            node_id: NodeId::from(id),
            status: NodeRunStatus::Succeeded,
            iteration: 1,
            token_usage: TokenUsage::default(),
            quota_status: QuotaStatus::Healthy,
            break_reason: None,
            outputs: BTreeMap::from([(
                PortId::from(port),
                FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
            )]),
            log_asset: None,
            error: None,
            composed_prompt: None,
        };
        let resume = NodeContinuationMode::ResumeCliSession {
            cli_session_id: "cli-c".to_owned(),
            recovery_brief: "continue".to_owned(),
        };
        // `input_ws` and `a` finished before the stop; `c` was cut; `b` never started.
        let checkpoint = RunCheckpoint {
            completed: BTreeMap::from([
                (NodeId::from("input_ws"), done("input_ws", ports::INPUT_OUT)),
                (NodeId::from("a"), done("a", ports::HARNESS_OUT_WORKSPACE)),
            ]),
            continuations: BTreeMap::from([(NodeId::from("c"), resume.clone())]),
            ..RunCheckpoint::default()
        };
        let end = coordinator
            .execute_flow_from_checkpoint(
                RunId::from("run-resume"),
                WorkspacePaths::of(tmp.path()),
                graph,
                &controls(SessionGuardLimits::default(), None),
                &checkpoint,
            )
            .await?;
        let RunEnd::Finished(report) = end else {
            panic!("expected a finished run, got {end:?}");
        };
        let mut ran = seen.lock().await.clone();
        ran.sort_by(|x, y| x.0.cmp(&y.0));
        assert_eq!(
            ran,
            [
                (NodeId::from("b"), None),
                (
                    NodeId::from("c"),
                    Some(FlowValue::Json(serde_json::to_value(&resume)?))
                ),
            ]
        );
        assert!(
            report
                .nodes
                .values()
                .all(|n| n.status == NodeRunStatus::Succeeded)
        );
        Ok(())
    }

    #[tokio::test]
    async fn live_branch_cap_two_bounds_worktrees_and_running_nodes_of_a_wide_fan_out() -> TestResult
    {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());
        let (active, max_active) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (finished, max_open_worktrees) =
            (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let harness = {
            let (active, max_active) = (Arc::clone(&active), Arc::clone(&max_active));
            let (finished, max_open) = (Arc::clone(&finished), Arc::clone(&max_open_worktrees));
            let worktrees = Arc::clone(&worktrees);
            Arc::new(ScriptedHarnessAdapter::new(move |_req, _log, _cancel| {
                let (active, max_active) = (Arc::clone(&active), Arc::clone(&max_active));
                let (finished, max_open) = (Arc::clone(&finished), Arc::clone(&max_open));
                let worktrees = Arc::clone(&worktrees);
                async move {
                    max_active
                        .fetch_max(active.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    // Worktrees created for nodes that have not finished yet.
                    let created = worktrees.acquires.lock().await.len();
                    max_open.fetch_max(
                        created.saturating_sub(finished.load(Ordering::SeqCst)),
                        Ordering::SeqCst,
                    );
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    finished.fetch_add(1, Ordering::SeqCst);
                    Ok(ok_outcome(json!({})))
                }
            }))
        };
        let (cap_tx, cap_rx) = watch::channel(2_usize);
        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: usize::MAX,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                asset_store: assets,
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        )
        .with_live_branch_cap(cap_rx);
        let branches: Vec<String> = (0..6).map(|i| format!("branch_{i}")).collect();
        let mut nodes = vec![make_node(
            "input_ws",
            NodeKind::Input {
                value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
            },
        )];
        nodes.extend(branches.iter().map(|b| make_harness(b)));
        let edges = (branches.iter())
            .map(|b| {
                make_edge(
                    &format!("e_{b}"),
                    "input_ws",
                    ports::INPUT_OUT,
                    b,
                    ports::HARNESS_IN_WORKSPACE,
                    EdgeKind::Forward,
                )
            })
            .collect();
        let graph = FlowGraph {
            id: FlowId::from("wide"),
            name: "Wide".to_owned(),
            description: String::new(),
            nodes,
            edges,
            ui_meta: None,
        };
        let report = coordinator
            .execute_flow(
                RunId::from("run-wide"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;
        drop(cap_tx);

        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(max_active.load(Ordering::SeqCst), 2);
        assert!(max_open_worktrees.load(Ordering::SeqCst) <= 2);
        assert_eq!(worktrees.acquires.lock().await.len(), 6);
        let mut running = BTreeSet::new();
        let mut max_running = 0;
        for event in sink.events.lock().await.iter() {
            if let RunEvent::NodeStateChanged {
                node_id, status, ..
            } = event
                && node_id.as_str().starts_with("branch_")
            {
                if *status == NodeRunStatus::Running {
                    running.insert(node_id.clone());
                } else {
                    running.remove(node_id);
                }
                max_running = max_running.max(running.len());
            }
        }
        assert_eq!(max_running, 2, "never more than 2 nodes Running at once");
        Ok(())
    }

    /// Lets every node in after `delay` in line.
    struct SlowPool(Duration);

    #[async_trait]
    impl ExecutionPermitPool for SlowPool {
        async fn acquire(&self, req: ExecutionPermitRequest) -> ContractResult<ExecutionPermit> {
            tokio::time::sleep(self.0).await;
            Ok(ExecutionPermit::granted(req.lane, self.0, ()))
        }
    }

    /// Keeps the one-at-a-time tools each request named.
    #[derive(Default)]
    struct NamingPool(Mutex<Vec<Vec<LibraryItemId>>>);

    #[async_trait]
    impl ExecutionPermitPool for NamingPool {
        async fn acquire(&self, req: ExecutionPermitRequest) -> ContractResult<ExecutionPermit> {
            self.0.lock().await.push(req.exclusive_items);
            Ok(ExecutionPermit::granted(req.lane, Duration::ZERO, ()))
        }
    }

    #[tokio::test]
    async fn a_node_asks_for_its_place_with_its_one_at_a_time_tools() -> TestResult {
        let pool = Arc::new(NamingPool::default());
        let tools = vec![LibraryItemId::from("lib_x")];
        let facts = NodePermitFacts {
            exclusive_items: tools.clone(),
            ..NodePermitFacts::default()
        };
        let harness = PermitGatedHarness {
            inner: Arc::new(ScriptedHarnessAdapter::new(|_req, _log, _cancel| async {
                Ok(ok_outcome(json!({})))
            })),
            pool: Arc::clone(&pool) as Arc<dyn ExecutionPermitPool>,
            session_id: None,
            top_session_id: None,
            bypass: None,
            nodes: BTreeMap::from([(NodeId::from("a"), facts)]),
            waits: Arc::new(QueueWaits::default()),
        };
        for node in ["a", "b"] {
            let req = HarnessRequest {
                run_id: RunId::from("run_1"),
                node_id: NodeId::from(node),
                iteration: 0,
                harness_id: None,
                command_line: flow_contracts::HarnessCommandLine::default(),
                output_globs: Vec::new(),
                workdir: PathBuf::new(),
                scratch_dir: PathBuf::new(),
                log_file: PathBuf::new(),
                inputs: BTreeMap::new(),
                tool_access: None,
            };
            let (log_tx, _log_rx) = mpsc::channel(4);
            harness
                .execute(req, log_tx, CancellationToken::new())
                .await?;
        }
        assert_eq!(*pool.0.lock().await, vec![tools, Vec::new()]);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_loop_member_waiting_in_line_past_the_timeout_is_not_broken_on_timeout() -> TestResult
    {
        let tmp = TempDir::new()?;
        let worktrees = Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()));
        let assets = Arc::new(MockAssetStore::new(tmp.path().join("cas")));
        let sink = Arc::new(RecordingEventSink::new());
        let waits = Arc::new(QueueWaits::default());
        let inner = Arc::new(ScriptedHarnessAdapter::new(|_req, _log, _cancel| async {
            tokio::time::sleep(Duration::from_millis(5)).await;
            Ok(ok_outcome(json!({ "done": false })))
        }));
        // Each round waits 150 ms in line, well past the loop's 60 ms timeout.
        let harness = Arc::new(PermitGatedHarness {
            inner,
            pool: Arc::new(SlowPool(Duration::from_millis(150))),
            session_id: None,
            top_session_id: None,
            bypass: None,
            nodes: BTreeMap::new(),
            waits: Arc::clone(&waits),
        });
        let coordinator = FlowCoordinator::new(
            CoordinatorConfig::default(),
            CoordinatorServices {
                worktree_driver: Arc::clone(&worktrees) as Arc<dyn WorktreeDriver>,
                asset_store: assets,
                harness_adapter: harness,
                event_sink: Arc::clone(&sink) as Arc<dyn RunEventSink>,
            },
        )
        .with_queue_waits(waits);
        let policy = LoopPolicy {
            max_iterations: nz(2),
            max_duration_ms: Some(60),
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
            id: FlowId::from("queued-loop"),
            name: "Queued Loop".to_owned(),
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
                    "e_entry",
                    "input_ws",
                    ports::INPUT_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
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
                RunId::from("run-queued-loop"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;
        assert_eq!(report.status, RunStatus::Succeeded);
        let Some(loop_snap) = report.nodes.get(&NodeId::from("loop_ctrl")) else {
            panic!("missing loop_ctrl snapshot");
        };
        assert_eq!(
            loop_snap.break_reason,
            Some(BreakReason::MaxIterationsReached),
            "both rounds ran: the time in line did not count"
        );
        Ok(())
    }

    /// Decision 2, loops too: a Try again's earlier try reaches a loop's member at its first
    /// start, in round 1 of its loop (which starts again), never in a later round; a cut node's
    /// work inside a loop that had not finished is still dropped.
    #[tokio::test]
    async fn an_earlier_try_reaches_a_loop_member_in_round_1_only() -> TestResult {
        let tmp = TempDir::new()?;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _, _| {
            let log = Arc::clone(&log);
            async move {
                let continuation = req.inputs.get(&PortId::from(CONTINUATION_PORT)).cloned();
                log.lock().await.push((req.iteration, continuation));
                Ok(ok_outcome(json!({ "done": false })))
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
            max_iterations: nz(2),
            max_duration_ms: None,
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: Vec::new(),
            exit_when: None,
        };
        let graph = FlowGraph {
            id: FlowId::from("retried-loop"),
            name: "Retried Loop".to_owned(),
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
                    "e_entry",
                    "input_ws",
                    ports::INPUT_OUT,
                    "loop_ctrl",
                    ports::LOOP_IN,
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
        let mode = |id: &str| NodeContinuationMode::ResumeCliSession {
            cli_session_id: id.to_owned(),
            recovery_brief: id.to_owned(),
        };
        let body = NodeId::from("body");
        let checkpoint = RunCheckpoint {
            continuations: BTreeMap::from([(body.clone(), mode("cut"))]),
            earlier_tries: BTreeMap::from([(body, mode("earlier"))]),
            ..RunCheckpoint::default()
        };
        let end = coordinator
            .execute_flow_from_checkpoint(
                RunId::from("run-retried-loop"),
                WorkspacePaths::of(tmp.path()),
                graph,
                &controls(SessionGuardLimits::default(), None),
                &checkpoint,
            )
            .await?;
        assert!(matches!(end, RunEnd::Finished(_)), "{end:?}");
        let earlier = FlowValue::Json(serde_json::to_value(mode("earlier"))?);
        assert_eq!(*seen.lock().await, [(1, Some(earlier)), (2, None)]);
        Ok(())
    }
}
