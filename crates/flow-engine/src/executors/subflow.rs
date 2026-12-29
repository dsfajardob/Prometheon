//! The executor of a flow step ([`NodeKind::SubFlow`], NESTED-02C): it builds the child
//! session's brief and given values, asks the daemon's [`SubFlowRunner`] for the child of its
//! work and returns what the child returned, with the head of the child's branch on its
//! `workspace` port so the parent's unit branch takes it in like an agent's work.

use std::{collections::BTreeMap, num::NonZeroU32, path::Path, sync::Arc};

use async_trait::async_trait;
use flow_contracts::{
    ContractError, ContractResult, FlowContextSnapshot, FlowValue, MAX_GIVEN_BINDINGS,
    NodeExecutionRequest, NodeExecutionResult, NodeExecutor, NodeKind, PortId,
    SUBFLOW_GIVEN_VALUE_MAX_BYTES, SessionStatus, SubFlowGivenValue, SubFlowRunOutcome,
    SubFlowRunRequest, SubFlowRunner, ports,
};
use serde_json::{Value, json};

use crate::{
    branch_gate::QueueWaits,
    flow_context::{parse_context_ref, resolve_context_ref},
    session_engine::tree::{SubFlowTerminalAction, subflow_terminal_action},
};

/// Why a flow step does not run outside a session: a plain run has no session to be the
/// child's parent.
pub const SUBFLOW_NEEDS_SESSION: &str =
    "A flow with a step that runs another flow starts as a session, not as a plain run.";

/// The output port that says how a stopped child ended (`status` and `reason`), for the
/// parent's router or break rule.
pub const SUBFLOW_OUT_CHILD_STATUS: &str = "child_status";

/// Runs a flow step through the daemon's [`SubFlowRunner`]. Its own result reports no tokens:
/// the child's runs are counted in the child.
pub struct SubFlowExecutor {
    runner: Arc<dyn SubFlowRunner>,
    context: Option<FlowContextSnapshot>,
    waits: Option<Arc<QueueWaits>>,
    round_report: Option<String>,
}

impl SubFlowExecutor {
    #[must_use]
    pub fn new(runner: Arc<dyn SubFlowRunner>) -> Self {
        Self {
            runner,
            context: None,
            waits: None,
            round_report: None,
        }
    }

    /// What the round (or the session) finished and delivered, for a step after the rounds:
    /// handed to the child with its brief.
    #[must_use]
    pub fn with_round_report(mut self, report: Option<String>) -> Self {
        self.round_report = report;
        self
    }

    /// The values of the round the run belongs to, which the `{name}` places of the step's
    /// `input_template` and its given values read. Without them `input` is the text on the
    /// step's prompt port, `round` the round of its key, and no node has a value yet.
    #[must_use]
    pub fn with_context(mut self, context: FlowContextSnapshot) -> Self {
        self.context = Some(context);
        self
    }

    /// The run's line, shared with its coordinator: a step whose child settled after the
    /// parent's pause leaves it, so the coordinator holds the node back instead of cutting it.
    #[must_use]
    pub fn with_queue_waits(mut self, waits: Arc<QueueWaits>) -> Self {
        self.waits = Some(waits);
        self
    }
}

#[async_trait]
impl NodeExecutor for SubFlowExecutor {
    async fn execute(&self, req: NodeExecutionRequest) -> ContractResult<NodeExecutionResult> {
        let NodeKind::SubFlow {
            flow_id,
            pinned_version,
            output_kind,
            input_template,
            given_bindings,
            folder_access,
            yolo,
            limits,
            skip_spec_if_card_is_spec,
        } = &req.node.kind
        else {
            return Err(ContractError::InvalidInput(format!(
                "SubFlowExecutor cannot execute node '{}', which runs no flow",
                req.node.id
            )));
        };
        let Some(run_key) = req.run_key.clone() else {
            return Err(ContractError::Other(SUBFLOW_NEEDS_SESSION.to_owned()));
        };
        let prompt_port = PortId::from(ports::HARNESS_IN_PROMPT);
        let prompt = if let Some(FlowValue::Text(text)) = req.inputs.get(&prompt_port) {
            text.as_str()
        } else {
            ""
        };
        let fallback_context;
        let context = if let Some(ctx) = &self.context {
            ctx
        } else {
            fallback_context = FlowContextSnapshot {
                input: prompt.to_owned(),
                round: NonZeroU32::new(run_key.scope.round).unwrap_or(NonZeroU32::MIN),
                nodes: BTreeMap::new(),
                previous: BTreeMap::new(),
                given: None,
            };
            &fallback_context
        };
        // An empty render falls back to what the step was handed, as an agent's prompt does.
        let brief = (input_template.as_deref())
            .map(|template| fill(template, context))
            .filter(|brief| !brief.trim().is_empty())
            .unwrap_or_else(|| prompt.to_owned());
        // A name with no value yet (`previous.*` in round 1) is left out, never handed empty.
        let given = (given_bindings.iter().flatten().take(MAX_GIVEN_BINDINGS))
            .filter_map(|one| {
                let value = match &one.value {
                    SubFlowGivenValue::Text { text } => text.clone(),
                    SubFlowGivenValue::Context { source } => {
                        let name = parse_context_ref(source).ok()?;
                        text_of(resolve_context_ref(&name, context)?)
                    }
                };
                Some((one.name.clone(), capped(value)))
            })
            .collect();
        // From the loop's second pass, what its check handed back, as an agent is told it.
        let feedback = match req.inputs.get(&PortId::from(ports::HARNESS_IN_FEEDBACK)) {
            Some(FlowValue::Text(text)) => text.trim().to_owned(),
            Some(FlowValue::Json(value)) => value.to_string(),
            Some(FlowValue::Asset(_) | FlowValue::Workspace(_) | FlowValue::Skip) | None => {
                String::new()
            }
        };
        let feedback = (req.iteration > 1 && !feedback.is_empty()).then(|| capped(feedback));
        let ask = SubFlowRunRequest {
            run_id: req.run_id.clone(),
            node_id: req.node.id.clone(),
            run_key,
            flow_id: flow_id.clone(),
            pinned_version: *pinned_version,
            output_kind: *output_kind,
            brief: capped(brief),
            given,
            folder_access: folder_access.clone(),
            yolo: *yolo,
            limits: *limits,
            skip_spec_if_card_is_spec: *skip_spec_if_card_is_spec,
            workspace_inputs: req.workspace_inputs,
            feedback,
            round_report: self.round_report.clone(),
        };
        // The runner gets the run's cancel token, so a stop reaches the child; the wait ends on
        // it at once whatever the runner does.
        let outcome = tokio::select! {
            biased;
            () = req.cancel.cancelled() => return Err(ContractError::Cancelled),
            outcome = self.runner.run_subflow(ask, req.cancel.clone()) => outcome?,
        };
        match subflow_terminal_action(outcome.status, outcome.reason.as_deref()) {
            Some(SubFlowTerminalAction::Return) => Ok(NodeExecutionResult {
                outputs: returned(&req.workspace.workspace_root, outcome),
                ..NodeExecutionResult::default()
            }),
            Some(SubFlowTerminalAction::Fail(sentence)) => Err(ContractError::Other(sentence)),
            // The parent's pause drained the step and the child settled without ending: the
            // node leaves the line and waits to run again, when it finds the same child.
            None => {
                if let Some(waits) = &self.waits {
                    waits.leave_line(&req.node.id);
                }
                Err(ContractError::Cancelled)
            }
        }
    }
}

/// What the step returns of its child: the head of the child's branch in the run's folder (or
/// its first head) on `workspace`, the child's `result`, `text` and `asset`, and for a child
/// that stopped, how it stopped on [`SUBFLOW_OUT_CHILD_STATUS`].
fn returned(root: &Path, outcome: SubFlowRunOutcome) -> BTreeMap<PortId, FlowValue> {
    let SubFlowRunOutcome {
        status,
        reason,
        mut outputs,
        mut heads,
        ..
    } = outcome;
    let shown = [
        ports::HARNESS_OUT_RESULT,
        ports::HARNESS_OUT_TEXT,
        ports::HARNESS_OUT_ASSET,
    ];
    let mut kept: BTreeMap<PortId, FlowValue> = (shown.into_iter().map(PortId::from))
        .filter_map(|port| outputs.remove(&port).map(|value| (port, value)))
        .collect();
    let head_idx = heads
        .iter()
        .position(|h| h.repo_root.as_path() == root)
        .or_else(|| (!heads.is_empty()).then_some(0));
    if let Some(idx) = head_idx {
        let port = PortId::from(ports::HARNESS_OUT_WORKSPACE);
        kept.insert(port, FlowValue::Workspace(heads.swap_remove(idx)));
    }
    if status != SessionStatus::Completed {
        let status = serde_json::to_value(status).unwrap_or_default();
        let port = PortId::from(SUBFLOW_OUT_CHILD_STATUS);
        kept.insert(
            port,
            FlowValue::Json(json!({ "status": status, "reason": reason })),
        );
    }
    kept
}

/// `template` with each `{name}` of the flow context replaced by its value (nothing when it
/// has none yet); braces around anything else stay as they are.
fn fill(template: &str, context: &FlowContextSnapshot) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some((head, tail)) = rest.split_once('{') {
        out.push_str(head);
        let Some((name, after)) = tail.split_once('}') else {
            out.push('{');
            rest = tail;
            break;
        };
        if let Ok(reference) = parse_context_ref(name.trim()) {
            let value = resolve_context_ref(&reference, context).map(text_of);
            out.push_str(&capped(value.unwrap_or_default()));
        } else {
            out.push('{');
            out.push_str(name);
            out.push('}');
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// A value as text: a string as it is, anything else as compact JSON.
fn text_of(value: Value) -> String {
    match value {
        Value::String(text) => text,
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_) => {
            value.to_string()
        }
    }
}

/// At most [`SUBFLOW_GIVEN_VALUE_MAX_BYTES`] bytes of `text`, cut at a character: the bound of
/// each value a step hands its child and of the child's brief.
fn capped(mut text: String) -> String {
    let end = (0..=SUBFLOW_GIVEN_VALUE_MAX_BYTES.min(text.len()))
        .rev()
        .find(|&at| text.is_char_boundary(at))
        .unwrap_or(0);
    text.truncate(end);
    text
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, time::Duration};

    use flow_contracts::{
        ContextNodeValue, FlowId, FlowNode, GitSnapshot, NodeId, NodePosition, OutputKind, RunId,
        RunKey, RunKeyScope, SessionId, SubFlowGiven, SubFlowYolo, TurnId, WorkspacePaths,
        default_ports_for_kind,
    };
    use tokio::sync::Mutex;
    use tokio_util::sync::CancellationToken;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Gives its answer once (or waits forever without one) and keeps what it was asked.
    struct FakeRunner {
        answer: Mutex<Option<ContractResult<SubFlowRunOutcome>>>,
        asked: Mutex<Vec<(SubFlowRunRequest, CancellationToken)>>,
    }

    #[async_trait]
    impl SubFlowRunner for FakeRunner {
        async fn run_subflow(
            &self,
            req: SubFlowRunRequest,
            cancel: CancellationToken,
        ) -> ContractResult<SubFlowRunOutcome> {
            self.asked.lock().await.push((req, cancel));
            let answer = self.answer.lock().await.take();
            match answer {
                Some(answer) => answer,
                None => std::future::pending().await,
            }
        }
    }

    fn runner(answer: Option<ContractResult<SubFlowRunOutcome>>) -> Arc<FakeRunner> {
        let (answer, asked) = (Mutex::new(answer), Mutex::default());
        Arc::new(FakeRunner { answer, asked })
    }

    fn snap(root: &str, sha: &str) -> GitSnapshot {
        let (repo_root, commit_sha) = (PathBuf::from(root), sha.to_owned());
        let (hidden_ref, diff_asset) = (String::new(), None);
        GitSnapshot {
            repo_root,
            commit_sha,
            hidden_ref,
            diff_asset,
            folder_heads: None,
        }
    }

    fn outcome(status: SessionStatus) -> SubFlowRunOutcome {
        let outputs = [("text", "drawn"), ("workspace", "not a head"), ("log", "x")];
        SubFlowRunOutcome {
            child_session_id: SessionId::new("ses_child"),
            attempt: NonZeroU32::MIN,
            status,
            reason: Some("enough.".to_owned()),
            outputs: (outputs.iter())
                .map(|(port, text)| (PortId::from(*port), FlowValue::Text((*text).to_owned())))
                .collect(),
            heads: vec![snap("/elsewhere", "other_head"), snap("/ws", "child_head")],
        }
    }

    fn request(keyed: bool, template: Option<&str>) -> NodeExecutionRequest {
        let given = |name: &str, value| SubFlowGiven {
            name: name.to_owned(),
            value,
        };
        let text = |t: String| SubFlowGivenValue::Text { text: t };
        let source = |s: &str| SubFlowGivenValue::Context { source: s.into() };
        let mut given_bindings = vec![
            given("tone", text("calm".into())),
            given("plan", source("plan.text")),
            given("later", source("previous.plan.text")),
            given("long", text("é".repeat(SUBFLOW_GIVEN_VALUE_MAX_BYTES))),
        ];
        given_bindings.extend((0..40).map(|n| given(&format!("n{n}"), text(n.to_string()))));
        let kind = NodeKind::SubFlow {
            flow_id: FlowId::from("flw_art"),
            pinned_version: NonZeroU32::new(2),
            output_kind: OutputKind::Text,
            input_template: template.map(str::to_owned),
            given_bindings: Some(given_bindings),
            folder_access: None,
            yolo: Some(SubFlowYolo::On),
            limits: None,
            skip_spec_if_card_is_spec: None,
        };
        let (inputs, outputs) = default_ports_for_kind(&kind);
        let node = FlowNode {
            id: NodeId::from("art"),
            label: "Art".to_owned(),
            position: NodePosition::default(),
            kind,
            inputs,
            outputs,
            ui_meta: None,
        };
        let scope = RunKeyScope {
            session_id: SessionId::new("ses_p"),
            round: 3,
            turn_id: TurnId("trn_1".to_owned()),
            card_id: None,
            revision: NonZeroU32::MIN,
        };
        let key = (node.id.clone(), 1);
        let prompt = BTreeMap::from([(PortId::from("prompt"), FlowValue::Text("a dog".into()))]);
        let ws = WorkspacePaths::of(Path::new("/ws"));
        NodeExecutionRequest::new(
            RunId::from("run_1"),
            ws,
            node,
            1,
            prompt,
            Default::default(),
            None,
        )
        .with_workspace_inputs(vec![(NodeId::from("plan"), snap("/ws", "base"))])
        .with_run_key(keyed.then_some(RunKey {
            scope,
            node_id: key.0,
            iteration: key.1,
        }))
    }

    #[tokio::test]
    async fn a_flow_step_needs_a_session_and_hands_its_child_a_bounded_brief() -> TestResult {
        let fake = runner(None);
        let plain = SubFlowExecutor::new(Arc::<FakeRunner>::clone(&fake));
        let refused = plain.execute(request(false, None)).await;
        let refused = refused.err().map(|e| e.to_string());
        assert_eq!(refused.as_deref(), Some(SUBFLOW_NEEDS_SESSION));
        assert!(fake.asked.lock().await.is_empty());

        let template = "Draw {input} in round {round} after { plan.text }; keep {not a name} {";
        let context = FlowContextSnapshot {
            input: "a cat".to_owned(),
            round: NonZeroU32::MIN,
            nodes: BTreeMap::from([(
                NodeId::from("plan"),
                ContextNodeValue::Text {
                    text: "the plan".into(),
                },
            )]),
            previous: BTreeMap::new(),
            given: None,
        };
        let drawn = "Draw a cat in round 1 after the plan; keep {not a name} {";
        let cases = [
            (Some(context), Some(template), drawn, Some("the plan")),
            // Without the round's values: `input` is the prompt, `round` the key's round.
            (None, Some("{input} in {round}"), "a dog in 3", None),
            (None, None, "a dog", None),
        ];
        for (context, template, brief, plan) in cases {
            let fake = runner(Some(Ok(outcome(SessionStatus::Completed))));
            let step = SubFlowExecutor::new(Arc::<FakeRunner>::clone(&fake));
            let step = match context {
                Some(context) => step.with_context(context),
                None => step,
            };
            step.execute(request(true, template)).await?;
            let asked = fake.asked.lock().await;
            let (ask, _) = asked.first().ok_or("the runner was not asked")?;
            assert_eq!(ask.brief, brief);
            let key = ask.run_key.to_string();
            assert_eq!(key, "s=ses_p/r=3/t=trn_1/v=1/n=art/i=1");
            let fixed = (&ask.flow_id, ask.pinned_version, ask.output_kind, ask.yolo);
            let flow = FlowId::from("flw_art");
            let want = (
                &flow,
                NonZeroU32::new(2),
                OutputKind::Text,
                Some(SubFlowYolo::On),
            );
            assert_eq!(fixed, want);
            let handed = [(NodeId::from("plan"), snap("/ws", "base"))];
            assert_eq!(ask.workspace_inputs, handed);
            // At most 32 values, each at most 16 KiB; a name with no value is left out.
            let given = &ask.given;
            assert_eq!(given.get("plan").map(String::as_str), plan);
            assert_eq!(given.len(), 30 + usize::from(plan.is_some()));
            assert!(given.contains_key("n27") && !given.contains_key("n28"));
            assert!(!given.contains_key("later"));
            assert_eq!(given.get("tone").map(String::as_str), Some("calm"));
            let long = given.get("long").map(String::len);
            assert_eq!(long, Some(SUBFLOW_GIVEN_VALUE_MAX_BYTES));
            assert_eq!(ask.feedback, None);
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_loop_s_second_pass_tells_the_child_what_its_check_found() -> TestResult {
        let found = json!({"verdict": "rejected", "findings": ["too dark"]});
        for (pass, want) in [(1, None), (2, Some(found.to_string()))] {
            let fake = runner(Some(Ok(outcome(SessionStatus::Completed))));
            let mut req = request(true, None);
            req.iteration = pass;
            let port = PortId::from(ports::HARNESS_IN_FEEDBACK);
            req.inputs.insert(port, FlowValue::Json(found.clone()));
            SubFlowExecutor::new(Arc::<FakeRunner>::clone(&fake))
                .execute(req)
                .await?;
            let asked = fake.asked.lock().await;
            let (ask, _) = asked.first().ok_or("the runner was not asked")?;
            assert_eq!(ask.feedback, want, "pass {pass}");
        }
        Ok(())
    }

    /// What the runner answers, what the step gives (its `child_status`, or its error's
    /// text), and whether it left the line.
    type Case = (
        ContractResult<SubFlowRunOutcome>,
        Result<Option<Value>, String>,
        bool,
    );

    #[tokio::test]
    async fn a_flow_step_returns_or_fails_as_its_child_ended() -> TestResult {
        use SessionStatus as S;
        let stopped = |status: &str| json!({ "status": status, "reason": "enough." });
        let inside = |how: &str| {
            format!("The session inside {how}: enough. Go on inside, or start it again.")
        };
        let cases: [Case; 7] = [
            (Ok(outcome(S::Completed)), Ok(None), false),
            (Ok(outcome(S::Stopped)), Ok(Some(stopped("Stopped"))), false),
            (
                Ok(outcome(S::StoppedAtLimit)),
                Ok(Some(stopped("StoppedAtLimit"))),
                false,
            ),
            (Ok(outcome(S::Failed)), Err(inside("failed")), false),
            (
                Ok(outcome(S::Cancelled)),
                Err(inside("was cancelled")),
                false,
            ),
            // The parent's pause: the child settled paused, the node leaves the line.
            (
                Ok(outcome(S::Paused)),
                Err("execution cancelled".into()),
                true,
            ),
            (
                Err(ContractError::Cancelled),
                Err("execution cancelled".into()),
                false,
            ),
        ];
        for (answer, want, left_line) in cases {
            let waits = Arc::new(QueueWaits::default());
            let step =
                SubFlowExecutor::new(runner(Some(answer))).with_queue_waits(Arc::clone(&waits));
            let got = step.execute(request(true, None)).await;
            assert_eq!(
                waits.take_left_line(&NodeId::from("art")),
                left_line,
                "{want:?}"
            );
            let (result, status) = match (got, want) {
                (Err(err), Err(want)) => {
                    assert_eq!(err.to_string(), want);
                    continue;
                }
                (Ok(result), Ok(status)) => (result, status),
                (got, want) => panic!("{want:?}: got {:?}", got.map(|r| r.outputs)),
            };
            let mut want = BTreeMap::from([
                (PortId::from("text"), FlowValue::Text("drawn".into())),
                (
                    PortId::from("workspace"),
                    FlowValue::Workspace(snap("/ws", "child_head")),
                ),
            ]);
            if let Some(status) = status {
                want.insert(
                    PortId::from(SUBFLOW_OUT_CHILD_STATUS),
                    FlowValue::Json(status),
                );
            }
            assert_eq!(result.outputs, want);
            assert_eq!(result.token_usage, flow_contracts::TokenUsage::default());
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_cancel_reaches_the_child_and_ends_the_wait_at_once() -> TestResult {
        let fake = runner(None);
        let req = request(true, None);
        let cancel = req.cancel.clone();
        let step = SubFlowExecutor::new(Arc::<FakeRunner>::clone(&fake));
        let running = tokio::spawn(async move { step.execute(req).await });
        for _ in 0..200 {
            if !fake.asked.lock().await.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        cancel.cancel();
        let ended = tokio::time::timeout(Duration::from_secs(5), running).await??;
        assert!(matches!(ended, Err(ContractError::Cancelled)));
        let asked = fake.asked.lock().await;
        assert!(asked.first().is_some_and(|(_, token)| token.is_cancelled()));
        Ok(())
    }
}
