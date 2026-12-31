//! A step's conversation run through the coordinator with a scripted CLI: the turns alternate in
//! order, each prompt carries the turn before it, and an agent that agrees ends it.

#[cfg(test)]
mod cases {
    use std::sync::Arc;

    use flow_contracts::{
        AssetStore, EdgeKind, FlowGraph, FlowGraphUiMeta, FlowId, FlowNodeUiMeta, FlowTalkLineDef,
        FlowTurnDef, FlowValue, HarnessOutcome, NodeId, NodeKind, NodeRunStatus, QuotaStatus,
        RunEventSink, RunId, RunStatus, StepId, TokenUsage, WorkspacePaths, WorktreeDriver, ports,
    };
    use serde_json::json;
    use tempfile::TempDir;
    use tokio::sync::Mutex;
    use tokio_util::sync::CancellationToken;

    use super::super::harness::*;
    use crate::{
        coordinator::{CoordinatorConfig, CoordinatorServices, FlowCoordinator},
        session_engine::conversation::{turn_note, unroll},
    };

    /// The repo → `a` and `b` of step `talk` (N turns), a talk line between them, unrolled, each
    /// turn's note in its prompt as the daemon puts it there.
    fn talking_step(root: &std::path::Path, turns: u32) -> Result<FlowGraph, serde_json::Error> {
        let mut step: FlowTurnDef = serde_json::from_value(
            json!({"id": "talk", "order_index": 0, "title": "Talk", "description": ""}),
        )?;
        step.conversation_turns = Some(turns);
        let in_step = |mut n: flow_contracts::FlowNode| {
            n.label = n.id.as_str().to_uppercase();
            n.ui_meta = Some(FlowNodeUiMeta {
                turn_id: Some(StepId::from("talk")),
                ..FlowNodeUiMeta::default()
            });
            if let NodeKind::Harness {
                prompt_template,
                args_template,
                ..
            } = &mut n.kind
            {
                *prompt_template = format!("Work as {}.", n.label);
                *args_template = vec!["{{prompt}}".to_owned()];
            }
            n
        };
        let ws = |id: &str, to: &str| {
            make_edge(
                id,
                "repo",
                ports::INPUT_OUT,
                to,
                ports::HARNESS_IN_WORKSPACE,
                EdgeKind::Forward,
            )
        };
        let mut graph = FlowGraph {
            id: FlowId::from("talk"),
            name: "Talk".to_owned(),
            description: String::new(),
            nodes: vec![
                make_node(
                    "repo",
                    NodeKind::Input {
                        value: FlowValue::Workspace(base_workspace_snapshot(root)),
                    },
                ),
                in_step(make_harness("a")),
                in_step(make_harness("b")),
            ],
            edges: vec![ws("e_a", "a"), ws("e_b", "b")],
            ui_meta: Some(FlowGraphUiMeta {
                turns: vec![step.clone()],
                talk_lines: Some(vec![FlowTalkLineDef {
                    id: "line".into(),
                    from_node: NodeId::from("a"),
                    to_node: NodeId::from("b"),
                    direction: None,
                    turn_id: None,
                    enabled: None,
                    max_messages: None,
                    purpose: None,
                    step_overrides: None,
                }]),
                ..FlowGraphUiMeta::default()
            }),
        };
        unroll(&mut graph, &step);
        let bound = graph.clone();
        for node in &mut graph.nodes {
            if let (
                Some(note),
                NodeKind::Harness {
                    prompt_template, ..
                },
            ) = (turn_note(&bound, &node.id), &mut node.kind)
            {
                *prompt_template = format!("{prompt_template}\n\n{note}");
            }
        }
        Ok(graph)
    }

    /// Runs `graph` with a CLI answering `answer(node)`; the nodes in the order they ran, with
    /// their prompts, and the run's report.
    async fn run(
        tmp: &TempDir,
        graph: FlowGraph,
        answer: fn(&str) -> &'static str,
    ) -> Result<
        (
            Vec<(String, String)>,
            crate::coordinator::RunExecutionReport,
        ),
        Box<dyn std::error::Error>,
    > {
        let seen: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
        let log = Arc::clone(&seen);
        let harness = Arc::new(ScriptedHarnessAdapter::new(move |req, _tx, _cancel| {
            let log = Arc::clone(&log);
            async move {
                let prompt = req.command_line.args.join(" ");
                log.lock().await.push((req.node_id.to_string(), prompt));
                Ok(HarnessOutcome {
                    exit_code: 0,
                    token_usage: TokenUsage {
                        input_tokens: 1,
                        output_tokens: 1,
                    },
                    quota_status: QuotaStatus::Healthy,
                    stdout_json: None,
                    stdout_text: answer(req.node_id.as_str()).to_owned(),
                    captured_files: Vec::new(),
                })
            }
        }));
        let coordinator = FlowCoordinator::new(
            CoordinatorConfig::default(),
            CoordinatorServices {
                worktree_driver: Arc::new(MockWorktreeDriver::new(tmp.path().to_path_buf()))
                    as Arc<dyn WorktreeDriver>,
                asset_store: Arc::new(MockAssetStore::new(tmp.path().join("cas")))
                    as Arc<dyn AssetStore>,
                harness_adapter: harness,
                event_sink: Arc::new(RecordingEventSink::new()) as Arc<dyn RunEventSink>,
            },
        );
        let report = coordinator
            .execute_flow(
                RunId::from("run-talk"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;
        let seen = seen.lock().await.clone();
        Ok((seen, report))
    }

    #[tokio::test]
    async fn three_turns_alternate_and_each_prompt_carries_the_other_answer() -> TestResult {
        let tmp = TempDir::new()?;
        let graph = talking_step(tmp.path(), 3)?;
        let (seen, report) = run(&tmp, graph, |node| match node {
            "a" => "Use a queue.",
            "b" => "A queue drops order; use a log.",
            _ => "A log it is, with compaction.",
        })
        .await?;
        assert_eq!(report.status, RunStatus::Succeeded);
        let order: Vec<&str> = seen.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(order, ["a", "b", "a__turn3"]);
        let prompt = |at: usize| seen.get(at).map_or("", |(_, p)| p.as_str());
        assert!(!prompt(0).contains("said:"));
        assert!(prompt(1).contains("turn 2 of 3") && prompt(1).contains("A said:\n\nUse a queue."));
        assert!(
            prompt(2).contains("turn 3 of 3")
                && prompt(2).contains("B said:\n\nA queue drops order; use a log.")
        );
        Ok(())
    }

    #[tokio::test]
    async fn an_agent_that_agrees_ends_the_conversation() -> TestResult {
        let tmp = TempDir::new()?;
        let graph = talking_step(tmp.path(), 4)?;
        let (seen, report) = run(&tmp, graph, |node| match node {
            "a" => "Use a queue.",
            "b" => "AGREED\nA queue is right.",
            _ => "should not run",
        })
        .await?;
        assert_eq!(report.status, RunStatus::Succeeded);
        let order: Vec<&str> = seen.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(order, ["a", "b"]);
        let status = |id: &str| report.nodes.get(&NodeId::from(id)).map(|s| s.status);
        assert_eq!(status("a__turn3"), Some(NodeRunStatus::Skipped));
        assert_eq!(status("b__turn4"), Some(NodeRunStatus::Skipped));
        Ok(())
    }
}
