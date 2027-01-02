#[cfg(test)]
mod cases {
    use std::{
        collections::{BTreeMap, BTreeSet, VecDeque},
        sync::Arc,
        time::Duration,
    };

    use async_trait::async_trait;
    use flow_contracts::{
        BreakReason, EdgeKind, FlowGraph, FlowId, FlowNode, FlowValue, HarnessOutcome, LoopPolicy,
        NodeId, NodeKind, NodeRunStatus, QuotaStatus, RunEvent, RunEventSink, RunId, RunStatus,
        TokenUsage, WorkspacePaths, ports,
        session_runtime::{Actor, BreakpointActionRequest, HeldBreakpointState},
    };
    use tempfile::TempDir;
    use tokio::sync::Mutex;
    use tokio_util::sync::CancellationToken;

    use super::super::harness::*;
    use crate::{
        coordinator::{
            BreakpointDecision, BreakpointHandler, CoordinatorConfig, CoordinatorServices,
            EngineError, FlowCoordinator, RunBreakpoints,
        },
        session_engine::breakpoints::BreakpointPlan,
    };

    struct ScriptedBreakpoints {
        decisions: Mutex<VecDeque<BreakpointActionRequest>>,
        hits: Mutex<Vec<(HeldBreakpointState, Option<String>)>>,
    }

    #[async_trait]
    impl BreakpointHandler for ScriptedBreakpoints {
        async fn breakpoint_hit(
            &self,
            held: &HeldBreakpointState,
            refusal: Option<&str>,
        ) -> BreakpointDecision {
            self.hits
                .lock()
                .await
                .push((held.clone(), refusal.map(str::to_owned)));
            let action = self.decisions.lock().await.pop_front();
            BreakpointDecision {
                action: action.unwrap_or(BreakpointActionRequest::ContinueRemovingBreakpoint),
                by: Actor::User,
            }
        }
    }

    /// Runs the held node once its gate opens, or after `delay`.
    struct GatedBreakpoints {
        gate: tokio::sync::Notify,
        delay: Option<Duration>,
        hits: Mutex<Vec<NodeId>>,
    }

    #[async_trait]
    impl BreakpointHandler for GatedBreakpoints {
        async fn breakpoint_hit(
            &self,
            held: &HeldBreakpointState,
            _refusal: Option<&str>,
        ) -> BreakpointDecision {
            self.hits.lock().await.push(held.node_id.clone());
            match self.delay {
                Some(delay) => tokio::time::sleep(delay).await,
                None => self.gate.notified().await,
            }
            BreakpointDecision {
                action: BreakpointActionRequest::Run {
                    brief: None,
                    named_values: None,
                },
                by: Actor::User,
            }
        }
    }

    /// A coordinator whose harness records each prompt it runs and answers `out:<prompt>`.
    fn bp_coordinator(
        tmp: &TempDir,
        ran: &Arc<Mutex<Vec<String>>>,
        sink: &Arc<RecordingEventSink>,
    ) -> FlowCoordinator {
        let ran = Arc::clone(ran);
        let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _log, _cancel| {
            let ran = Arc::clone(&ran);
            async move {
                let prompt = req.command_line.args.join(" ");
                ran.lock().await.push(prompt.clone());
                if prompt == "slow" {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage::default(),
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: None,
                    stdout_text: format!("out:{prompt}"),
                    captured_files: Vec::new(),
                })
            }
        }));
        FlowCoordinator::new(
            CoordinatorConfig::default(),
            CoordinatorServices {
                worktree_driver: Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf())),
                asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas"))),
                harness_adapter: harness,
                event_sink: Arc::clone(sink) as Arc<dyn RunEventSink>,
            },
        )
    }

    /// A bound agent: a static brief `B` and the upstream handoff in `{{prompt}}`.
    fn bound_agent(id: &str) -> FlowNode {
        let mut node = make_harness(id);
        if let NodeKind::Harness {
            args_template,
            prompt_template,
            static_vars,
            ..
        } = &mut node.kind
        {
            *args_template = vec!["{{prompt}}".to_owned()];
            *prompt_template = "{{requirement}}: {{prompt}}".to_owned();
            *static_vars = Some(BTreeMap::from([
                ("brief".to_owned(), "B".to_owned()),
                ("requirement".to_owned(), "B".to_owned()),
            ]));
        }
        node
    }

    /// `draft` feeds `first`; `first`'s text feeds `second` when given, else `draft` feeds it too.
    fn bp_graph(first: &str, second: &str, chained: bool) -> FlowGraph {
        let (src, port) = if chained {
            (first, ports::HARNESS_OUT_TEXT)
        } else {
            ("draft", ports::INPUT_OUT)
        };
        FlowGraph {
            id: FlowId::from("bp"),
            name: "Breakpoints".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "draft",
                    NodeKind::Input {
                        value: FlowValue::Text("draft".to_owned()),
                    },
                ),
                bound_agent(first),
                bound_agent(second),
            ],
            edges: vec![
                make_edge(
                    "e1",
                    "draft",
                    ports::INPUT_OUT,
                    first,
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
                make_edge(
                    "e2",
                    src,
                    port,
                    second,
                    ports::HARNESS_IN_PROMPT,
                    EdgeKind::Forward,
                ),
            ],
            ui_meta: None,
        }
    }

    fn bp_plan(target: &str) -> BreakpointPlan {
        use flow_contracts::{OutputContract, SessionId, session_runtime::BreakpointTarget};
        BreakpointPlan {
            session_id: SessionId::from("s1"),
            turn_id: None,
            card_id: None,
            targets: vec![BreakpointTarget::Node {
                node_id: NodeId::from(target),
            }],
            step_mode: false,
            output_contracts: ["h1", "h2", "a", "b"]
                .into_iter()
                .map(|id| {
                    let text = OutputContract::Text {
                        expected_files: Vec::new(),
                    };
                    (NodeId::from(id), text)
                })
                .collect(),
            unrequired_outputs: BTreeSet::new(),
            pause_next: false,
        }
    }

    #[tokio::test]
    async fn breakpoints_show_what_runs_edit_step_and_skip_with_checked_manual_output() -> TestResult
    {
        use flow_contracts::session_runtime::RunOverrideKind;
        let run = |brief: Option<&str>, step: bool| {
            let brief = brief.map(str::to_owned);
            if step {
                BreakpointActionRequest::Step {
                    brief,
                    named_values: None,
                }
            } else {
                BreakpointActionRequest::Run {
                    brief,
                    named_values: None,
                }
            }
        };
        let skip =
            |value: FlowValue| BreakpointActionRequest::SkipWithManualOutput { output: value };
        // (breakpoint, decisions, prompts run, holds, previews, refusals, audits)
        let cases = [
            (
                "h2",
                vec![run(Some("E"), false)],
                vec!["B: draft", "E: out:B: draft"],
                vec!["h2"],
                vec!["B: out:B: draft"],
                0,
                vec![("h2", RunOverrideKind::EditedBrief)],
            ),
            (
                "h1",
                vec![
                    skip(FlowValue::Skip),
                    skip(FlowValue::Text("by hand".to_owned())),
                ],
                vec!["B: by hand"],
                vec!["h1", "h1"],
                vec!["B: draft", "B: draft"],
                1,
                vec![("h1", RunOverrideKind::ManualOutput)],
            ),
            (
                "h1",
                vec![run(None, true), run(None, false)],
                vec!["B: draft", "B: out:B: draft"],
                vec!["h1", "h2"],
                vec!["B: draft", "B: out:B: draft"],
                0,
                vec![],
            ),
        ];
        for (target, decisions, prompts, holds, previews, refusals, audits) in cases {
            let tmp = TempDir::new()?;
            let ran = Arc::new(Mutex::new(Vec::<String>::new()));
            let coordinator = bp_coordinator(&tmp, &ran, &Arc::new(RecordingEventSink::new()));
            let handler = Arc::new(ScriptedBreakpoints {
                decisions: Mutex::new(decisions.into()),
                hits: Mutex::new(Vec::new()),
            });
            let breakpoints = RunBreakpoints {
                plan: bp_plan(target),
                handler: Arc::clone(&handler) as Arc<dyn BreakpointHandler>,
            };
            let report = coordinator
                .execute_flow_with_breakpoints(
                    RunId::from("run-bp"),
                    WorkspacePaths::of(tmp.path()),
                    bp_graph("h1", "h2", true),
                    CancellationToken::new(),
                    Some(breakpoints),
                )
                .await?;
            assert_eq!(report.status, RunStatus::Succeeded);
            assert_eq!(*ran.lock().await, prompts);
            let hits = handler.hits.lock().await;
            let held: Vec<&str> = hits.iter().map(|(h, _)| h.node_id.as_str()).collect();
            assert_eq!(held, holds);
            let shown: Vec<&str> = hits
                .iter()
                .map(|(h, _)| h.resolved_prompt.as_str())
                .collect();
            assert_eq!(shown, previews);
            assert_eq!(hits.iter().filter(|(_, r)| r.is_some()).count(), refusals);
            let got: Vec<(&str, Vec<RunOverrideKind>)> = report
                .override_audits
                .iter()
                .map(|(node, audit)| (node.as_str(), audit.overrides.clone()))
                .collect();
            let want: Vec<(&str, Vec<RunOverrideKind>)> =
                audits.into_iter().map(|(n, k)| (n, vec![k])).collect();
            assert_eq!(got, want);
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_held_node_lets_parallel_nodes_finish_and_a_cancel_stops_the_hold() -> TestResult {
        for cancel_while_held in [false, true] {
            let tmp = TempDir::new()?;
            let ran = Arc::new(Mutex::new(Vec::<String>::new()));
            let sink = Arc::new(RecordingEventSink::new());
            let coordinator = bp_coordinator(&tmp, &ran, &sink);
            let handler = Arc::new(GatedBreakpoints {
                gate: tokio::sync::Notify::new(),
                delay: None,
                hits: Mutex::new(Vec::new()),
            });
            let cancel = CancellationToken::new();
            let run = coordinator.execute_flow_with_breakpoints(
                RunId::from("run-par"),
                WorkspacePaths::of(tmp.path()),
                bp_graph("a", "b", false),
                cancel.clone(),
                Some(RunBreakpoints {
                    plan: bp_plan("a"),
                    handler: Arc::clone(&handler) as Arc<dyn BreakpointHandler>,
                }),
            );
            let events_for = |events: &[RunEvent], node: &str| -> Vec<NodeRunStatus> {
                events
                    .iter()
                    .filter_map(|event| {
                        if let RunEvent::NodeStateChanged {
                            node_id, status, ..
                        } = event
                            && node_id.as_str() == node
                        {
                            return Some(*status);
                        }
                        None
                    })
                    .collect()
            };
            let drive = async {
                for _ in 0..300 {
                    let events = sink.events.lock().await;
                    if events_for(&events, "b").contains(&NodeRunStatus::Succeeded) {
                        break;
                    }
                    drop(events);
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                let events = sink.events.lock().await;
                let seen = (events_for(&events, "b"), events_for(&events, "a"));
                drop(events);
                if cancel_while_held {
                    cancel.cancel();
                } else {
                    handler.gate.notify_one();
                }
                seen
            };
            let (report, (b_events, a_events)) = tokio::join!(run, drive);
            // b is Done while a is still held: a has not even started.
            assert!(b_events.contains(&NodeRunStatus::Succeeded), "{b_events:?}");
            assert!(a_events.is_empty(), "{a_events:?}");
            assert_eq!(*handler.hits.lock().await, vec![NodeId::from("a")]);
            if cancel_while_held {
                assert!(matches!(report, Err(EngineError::Cancelled)));
                assert_eq!(*ran.lock().await, vec!["B: draft"]);
            } else {
                assert_eq!(report?.status, RunStatus::Succeeded);
                assert_eq!(ran.lock().await.len(), 2);
            }
        }
        // A card target holds only one of the nodes that start together.
        use flow_contracts::{CardId, session_runtime::BreakpointTarget};
        let tmp = TempDir::new()?;
        let ran = Arc::new(Mutex::new(Vec::<String>::new()));
        let coordinator = bp_coordinator(&tmp, &ran, &Arc::new(RecordingEventSink::new()));
        let handler = Arc::new(GatedBreakpoints {
            gate: tokio::sync::Notify::new(),
            delay: Some(Duration::from_millis(50)),
            hits: Mutex::new(Vec::new()),
        });
        let mut plan = bp_plan("a");
        plan.card_id = Some(CardId::from("c1"));
        plan.targets = vec![BreakpointTarget::Card {
            card_id: CardId::from("c1"),
        }];
        let report = coordinator
            .execute_flow_with_breakpoints(
                RunId::from("run-card"),
                WorkspacePaths::of(tmp.path()),
                bp_graph("a", "b", false),
                CancellationToken::new(),
                Some(RunBreakpoints {
                    plan,
                    handler: Arc::clone(&handler) as Arc<dyn BreakpointHandler>,
                }),
            )
            .await?;
        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(handler.hits.lock().await.len(), 1);
        assert_eq!(ran.lock().await.len(), 2);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn time_held_does_not_count_toward_the_loop_timeout() -> TestResult {
        use flow_contracts::session_runtime::BreakpointTarget;
        let tmp = TempDir::new()?;
        let ran = Arc::new(Mutex::new(Vec::<String>::new()));
        let coordinator = bp_coordinator(&tmp, &ran, &Arc::new(RecordingEventSink::new()));
        let policy = LoopPolicy {
            max_iterations: nz(2),
            max_duration_ms: Some(100),
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: Vec::new(),
            exit_when: None,
        };
        let policy_rounds = policy.clone();
        let graph = FlowGraph {
            id: FlowId::from("held-loop"),
            name: "Held loop".to_owned(),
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
        let mut plan = bp_plan("body");
        plan.output_contracts.clear();
        let handler = Arc::new(GatedBreakpoints {
            gate: tokio::sync::Notify::new(),
            delay: Some(Duration::from_millis(150)),
            hits: Mutex::new(Vec::new()),
        });
        let report = coordinator
            .execute_flow_with_breakpoints(
                RunId::from("run-held-loop"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
                Some(RunBreakpoints {
                    plan,
                    handler: Arc::clone(&handler) as Arc<dyn BreakpointHandler>,
                }),
            )
            .await?;
        // Each round was held past the timeout, yet the loop ran both rounds.
        assert_eq!(handler.hits.lock().await.len(), 2);
        assert_eq!(ran.lock().await.len(), 2);
        let loop_snap = report.nodes.get(&NodeId::from("loop_ctrl"));
        assert_eq!(
            loop_snap.and_then(|s| s.break_reason.clone()),
            Some(BreakReason::MaxIterationsReached)
        );

        // Parallel members a and b are held together for 400 ms each round; j works 200 ms
        // unheld. The overlap counts once, so the 300 ms timeout ends the loop after round 2.
        let tmp = TempDir::new()?;
        let ran = Arc::new(Mutex::new(Vec::<String>::new()));
        let coordinator = bp_coordinator(&tmp, &ran, &Arc::new(RecordingEventSink::new()));
        let mut slow = make_harness("j");
        if let NodeKind::Harness { args_template, .. } = &mut slow.kind {
            *args_template = vec!["slow".to_owned()];
        }
        let edge = |id: &str, from: (&str, &str), to: (&str, &str), kind: EdgeKind| {
            make_edge(id, from.0, from.1, to.0, to.1, kind)
        };
        let graph = FlowGraph {
            id: FlowId::from("held-par-loop"),
            name: "Held parallel loop".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "input_ws",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(tmp.path())),
                    },
                ),
                make_node(
                    "loop_ctrl",
                    NodeKind::LoopController {
                        policy: LoopPolicy {
                            max_iterations: nz(3),
                            max_duration_ms: Some(300),
                            ..policy_rounds
                        },
                    },
                ),
                make_harness("a"),
                make_harness("b"),
                slow,
            ],
            edges: vec![
                edge(
                    "e_entry",
                    ("input_ws", ports::INPUT_OUT),
                    ("loop_ctrl", ports::LOOP_IN),
                    EdgeKind::Forward,
                ),
                edge(
                    "e_a",
                    ("loop_ctrl", ports::LOOP_CONTINUE),
                    ("a", ports::HARNESS_IN_FEEDBACK),
                    EdgeKind::Forward,
                ),
                edge(
                    "e_b",
                    ("loop_ctrl", ports::LOOP_CONTINUE),
                    ("b", ports::HARNESS_IN_FEEDBACK),
                    EdgeKind::Forward,
                ),
                edge(
                    "e_aj",
                    ("a", ports::HARNESS_OUT_WORKSPACE),
                    ("j", ports::HARNESS_IN_WORKSPACE),
                    EdgeKind::Forward,
                ),
                edge(
                    "e_bj",
                    ("b", ports::HARNESS_OUT_TEXT),
                    ("j", ports::HARNESS_IN_PROMPT),
                    EdgeKind::Forward,
                ),
                edge(
                    "e_back",
                    ("j", ports::HARNESS_OUT_WORKSPACE),
                    ("loop_ctrl", ports::LOOP_FEEDBACK),
                    EdgeKind::LoopBack,
                ),
            ],
            ui_meta: None,
        };
        let mut plan = bp_plan("a");
        plan.output_contracts.clear();
        plan.targets.push(BreakpointTarget::Node {
            node_id: NodeId::from("b"),
        });
        let handler = Arc::new(GatedBreakpoints {
            gate: tokio::sync::Notify::new(),
            delay: Some(Duration::from_millis(400)),
            hits: Mutex::new(Vec::new()),
        });
        let report = coordinator
            .execute_flow_with_breakpoints(
                RunId::from("run-held-par-loop"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
                Some(RunBreakpoints {
                    plan,
                    handler: Arc::clone(&handler) as Arc<dyn BreakpointHandler>,
                }),
            )
            .await?;
        assert_eq!(handler.hits.lock().await.len(), 4);
        assert_eq!(ran.lock().await.len(), 6);
        let loop_snap = report.nodes.get(&NodeId::from("loop_ctrl"));
        assert_eq!(
            loop_snap.and_then(|s| s.break_reason.clone()),
            Some(BreakReason::TimeoutReached)
        );
        Ok(())
    }
}
