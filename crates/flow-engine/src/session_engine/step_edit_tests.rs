use std::collections::BTreeSet;

use flow_contracts::{
    CreateSessionRequest, FlowConfigFile, HandoffMode, NodeId, OutputKind, Session, SessionId,
    SessionStatus, StepHandoffSet, StepId, StepInputDef, StepLinkAdd, StepTalkAdd, TurnId,
    TurnOutputRequirement, TurnStatus, UpdateSessionStepRequest,
};
use serde_json::json;

use super::{StepEditError, StepLock, edit_session_step, step_lock};
use crate::session_engine::launch::build_turns_from_flow;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// Three steps: `s1` (a1) feeds both agents of `s2` (a2, a3), `s2`'s a2 feeds `s3` (a4).
fn flow() -> Result<FlowConfigFile, serde_json::Error> {
    let agent = |id: &str, step: &str| json!({"node_id": id, "label": id, "agent_id": "agt_x", "turn_id": step, "position": {"x": 0, "y": 0}});
    let link = |id: &str, from: &str, port: &str, to: &str| json!({"id": id, "from_node": from, "from_port": port, "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"});
    let step = |id: &str, order: u32, out: &str| json!({"id": id, "order_index": order, "title": id, "description": "", "output_name": out, "output_kind": "Text"});
    serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_t", "name": "t", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [step("s1", 1, "spec"), step("s2", 2, "plan"), step("s3", 3, "code")],
        "inputs": [], "loops": [],
        "agents": [agent("a1", "s1"), agent("a2", "s2"), agent("a3", "s2"), agent("a4", "s3")],
        "connections": [
            link("e0", "start", "out", "a1"), link("e1", "a1", "text", "a2"),
            link("e2", "a1", "text", "a3"), link("e3", "a2", "text", "a4"),
        ],
    }))
}

fn session() -> Result<Session, Box<dyn std::error::Error>> {
    session_of(flow()?)
}

fn session_of(flow: FlowConfigFile) -> Result<Session, Box<dyn std::error::Error>> {
    let req: CreateSessionRequest = serde_json::from_value(json!({
        "project_id": null, "flow_id": "flw_t", "title": "t", "brief": "b", "yolo_enabled": false, "turns": [],
    }))?;
    let mut n = 0;
    let turns = build_turns_from_flow(
        &SessionId::new("ses_1"),
        &flow,
        &req,
        &BTreeSet::new(),
        &[],
        || {
            n += 1;
            TurnId::new(format!("trn_{n}"))
        },
    );
    let mut session: Session = serde_json::from_value(json!({
        "id": "ses_1", "project_name": "P", "title": "t", "brief": "b", "status": "Running",
        "yolo_enabled": false, "delivered_round": 0, "current_round": 1,
        "delivery_policy": "AfterEachCard", "commit_author_mode": "KeepAgentName", "turns": [], "cards": [],
        "timeline": [], "assets": [], "created_at_utc_ms": 1, "updated_at_utc_ms": 1,
        "launch_snapshot": {"flow": flow, "skipped_step_ids": [], "launched_at_utc_ms": 1},
    }))?;
    session.turns = turns;
    Ok(session)
}

fn set_status(session: &mut Session, step: &str, status: TurnStatus) {
    if let Some(t) =
        (session.turns.iter_mut()).find(|t| t.step_id.as_ref().map(StepId::as_str) == Some(step))
    {
        t.status = status;
        if status != TurnStatus::Pending {
            t.started_at_utc_ms = Some(5);
        }
    }
}

fn step(id: &str) -> StepId {
    StepId::from(id)
}

fn step_id(id: &str) -> StepId {
    step(id)
}

fn node(id: &str) -> NodeId {
    NodeId::from(id)
}

fn codes(err: &StepEditError) -> Vec<String> {
    match err {
        StepEditError::Invalid(errors) => errors.iter().map(|e| e.code.clone()).collect(),
        StepEditError::NotFound(_) | StepEditError::Locked(_) => Vec::new(),
    }
}

#[test]
fn only_a_step_that_has_not_started_may_change() -> TestResult {
    let mut s = session()?;
    set_status(&mut s, "s1", TurnStatus::Done);
    set_status(&mut s, "s2", TurnStatus::Running);
    let lock_of = |s: &Session, id: &str| {
        let turn = s.turns.iter().find(|t| t.step_id == Some(step(id)));
        turn.and_then(|t| step_lock(s, t))
    };
    assert_eq!(lock_of(&s, "s1"), Some(StepLock::Finished));
    assert_eq!(lock_of(&s, "s2"), Some(StepLock::Running));
    assert_eq!(lock_of(&s, "s3"), None);
    // A pending turn that ran before (a retry waits, an earlier round) keeps what it ran with.
    if let Some(t) = s.turns.get_mut(2) {
        t.started_at_utc_ms = Some(9);
    }
    assert_eq!(lock_of(&s, "s3"), Some(StepLock::Started));
    let req = UpdateSessionStepRequest {
        conversation_turns: Some(3),
        ..Default::default()
    };
    let err = edit_session_step(&s, &step("s2"), &req).err();
    assert_eq!(err, Some(StepEditError::Locked(StepLock::Running)));
    let mut ended = session()?;
    ended.status = SessionStatus::Completed;
    let err = edit_session_step(&ended, &step("s3"), &req).err();
    assert_eq!(err, Some(StepEditError::Locked(StepLock::SessionEnded)));
    Ok(())
}

#[test]
fn output_and_talking_turns_change_the_flow_and_the_turn() -> TestResult {
    let s = session()?;
    // Talking turns come with a talk line between the step's two agents.
    let req = UpdateSessionStepRequest {
        output_name: Some(" brief ".to_owned()),
        output_kind: Some(OutputKind::Data),
        output_optional: Some(true),
        conversation_turns: Some(4),
        add_talk_lines: Some(vec![StepTalkAdd {
            from_node: node("a2"),
            to_node: node("a3"),
            direction: None,
        }]),
        ..Default::default()
    };
    let edit = edit_session_step(&s, &step("s2"), &req).map_err(|e| format!("{e:?}"))?;
    let snap = edit.session.launch_snapshot.as_ref().ok_or("no snapshot")?;
    let s2 = snap
        .flow
        .turns
        .iter()
        .find(|t| t.id == step("s2"))
        .ok_or("no s2")?;
    assert_eq!(s2.output_name.as_deref(), Some("brief"));
    assert_eq!(s2.output_kind, Some(OutputKind::Data));
    assert_eq!((s2.optional, s2.conversation_turns), (Some(true), Some(4)));
    let turn = edit
        .session
        .turns
        .iter()
        .find(|t| t.id == edit.turn_id)
        .ok_or("no turn")?;
    assert_eq!(
        turn.output_spec.requirement,
        TurnOutputRequirement::Optional
    );
    assert_eq!(turn.output_spec.expected_kind, Some(OutputKind::Data));
    assert_eq!(edit.changed, ["output", "talking turns", "talk lines"]);

    // None clears the conversation; one turn, a bad name or a name taken is refused.
    let none = UpdateSessionStepRequest {
        conversation_turns: Some(0),
        ..Default::default()
    };
    let edit =
        edit_session_step(&edit.session, &step("s2"), &none).map_err(|e| format!("{e:?}"))?;
    let snap = edit.session.launch_snapshot.as_ref().ok_or("no snapshot")?;
    assert_eq!(
        snap.flow.turns.get(1).and_then(|t| t.conversation_turns),
        None
    );
    let bad = UpdateSessionStepRequest {
        conversation_turns: Some(1),
        output_name: Some("spec".to_owned()),
        ..Default::default()
    };
    let err = edit_session_step(&s, &step("s2"), &bad)
        .err()
        .ok_or("accepted")?;
    assert_eq!(codes(&err), ["duplicate_output_name", "out_of_range"]);
    // A name is kept as the flow editor keeps it; with nothing left the output has no name.
    let spaced = UpdateSessionStepRequest {
        output_name: Some(" two words!".to_owned()),
        ..Default::default()
    };
    let edit = edit_session_step(&s, &step("s2"), &spaced).map_err(|e| format!("{e:?}"))?;
    let snap = edit.session.launch_snapshot.as_ref().ok_or("no snapshot")?;
    let name = snap.flow.turns.get(1).and_then(|t| t.output_name.clone());
    assert_eq!(name.as_deref(), Some("two_words"));
    let blank = UpdateSessionStepRequest {
        output_name: Some(" !? ".to_owned()),
        ..Default::default()
    };
    let edit = edit_session_step(&s, &step("s2"), &blank).map_err(|e| format!("{e:?}"))?;
    let snap = edit.session.launch_snapshot.as_ref().ok_or("no snapshot")?;
    assert_eq!(
        snap.flow.turns.get(1).map(|t| t.output_name.clone()),
        Some(None)
    );
    Ok(())
}

#[test]
fn a_change_of_nothing_turns_no_agent_can_hold_or_a_blank_field_is_refused() -> TestResult {
    let s = session()?;
    let err = edit_session_step(&s, &step("s2"), &UpdateSessionStepRequest::default())
        .err()
        .ok_or("accepted")?;
    assert_eq!(codes(&err), ["nothing_to_change"]);
    // s3 has one agent, s2 two with no talk line between them: neither holds a conversation.
    let turns = UpdateSessionStepRequest {
        conversation_turns: Some(3),
        ..Default::default()
    };
    for id in ["s3", "s2"] {
        let err = edit_session_step(&s, &step(id), &turns)
            .err()
            .ok_or("accepted")?;
        assert_eq!(codes(&err), ["cannot_converse"]);
    }
    let blank = UpdateSessionStepRequest {
        inputs: Some(vec![StepInputDef::SelectedFields {
            source: "a1".to_owned(),
            fields: vec!["a".to_owned(), String::new()],
        }]),
        ..Default::default()
    };
    let err = edit_session_step(&s, &step("s2"), &blank)
        .err()
        .ok_or("accepted")?;
    assert_eq!(codes(&err), ["blank_field"]);
    Ok(())
}

#[test]
fn a_step_that_ran_in_an_earlier_round_stays_but_one_that_never_got_going_may_change() -> TestResult
{
    let lock_of = |s: &Session, id: &str| {
        let turn = s.turns.iter().find(|t| t.step_id == Some(step(id)));
        turn.and_then(|t| step_lock(s, t))
    };
    // A new round of a repeating session sets its steps back to pending; they ran in the round
    // before. A session that does not repeat goes by the turn's own status and start.
    let mut s = session()?;
    s.current_round = 3;
    assert_eq!(lock_of(&s, "s3"), None);
    let snap = s.launch_snapshot.as_mut().ok_or("no snapshot")?;
    snap.repeat = Some(serde_json::from_value(
        json!({"mode": {"kind": "rounds", "count": 3}}),
    )?);
    assert_eq!(lock_of(&s, "s3"), Some(StepLock::RanInRound(2)));
    let mut s = session()?;
    set_status(&mut s, "s3", TurnStatus::Failed);
    assert_eq!(lock_of(&s, "s3"), None);
    let agent = (s.turns.get_mut(2)).and_then(|t| t.agents.first_mut());
    agent.ok_or("no agent")?.duration_ms = 40;
    assert_eq!(lock_of(&s, "s3"), Some(StepLock::Finished));
    Ok(())
}

#[test]
fn a_change_a_launch_would_refuse_is_named_and_one_it_found_before_is_not() -> TestResult {
    use flow_contracts::{AgentId, AgentProfile, HarnessId, OutputContract};
    use std::collections::BTreeMap;
    let s = session()?;
    let text_agent: AgentProfile = serde_json::from_value(json!({
        "id": "agt_x", "project_id": null, "name": "x", "role": "worker", "avatar_cas_hash": null,
        "runtime": {"runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "", "effort": null,
            "system_prompt": "", "main_prompt": "Run",
            "tools": {"read": true, "edit": true, "shell": false, "web": false, "library_item_ids": []}},
        "output_contract": {"kind": "text", "expected_files": []},
        "budgets": {"timeout_secs": 300, "max_turns": null, "max_consults": null},
        "created_at_utc_ms": 0, "updated_at_utc_ms": 0,
    }))?;
    assert!(matches!(
        text_agent.output_contract,
        OutputContract::Text { .. }
    ));
    let agents: BTreeMap<AgentId, AgentProfile> = [(text_agent.id.clone(), text_agent)].into();
    let (harnesses, installed, off) = (
        BTreeMap::new(),
        BTreeSet::<HarnessId>::new(),
        BTreeSet::new(),
    );
    let ctx = crate::flow_validation::ValidationContext {
        agents: &agents,
        harnesses: &harnesses,
        installed_harnesses: &installed,
        disabled_nodes: &off,
    };
    // Its agents make text: cards from the step is what a launch refuses. An uninstalled CLI is
    // a problem before the change too, so it is not the change's.
    let cards = UpdateSessionStepRequest {
        output_kind: Some(OutputKind::Cards),
        ..Default::default()
    };
    let edit = edit_session_step(&s, &step("s3"), &cards).map_err(|e| format!("{e:?}"))?;
    let found = super::new_launch_problems(&s, &edit.session, &ctx);
    let found: Vec<_> = found.iter().map(|f| f.code.as_str()).collect();
    assert_eq!(found, ["turn_incompatible_output"]);
    let kept = UpdateSessionStepRequest {
        output_name: Some("notes".to_owned()),
        ..Default::default()
    };
    let edit = edit_session_step(&s, &step("s3"), &kept).map_err(|e| format!("{e:?}"))?;
    assert!(super::new_launch_problems(&s, &edit.session, &ctx).is_empty());
    Ok(())
}

#[test]
fn a_next_round_handoff_is_no_handoff_of_the_round() -> TestResult {
    let mut s = session()?;
    let snap = s.launch_snapshot.as_mut().ok_or("no snapshot")?;
    snap.flow.connections.push(serde_json::from_value(json!({
        "id": "nr", "from_node": "a4", "from_port": "text", "to_node": "a1", "to_port": "feedback",
        "kind": "Forward", "interaction": "NextRound",
    }))?);
    let remove = UpdateSessionStepRequest {
        remove_link_ids: Some(vec!["nr".to_owned()]),
        ..Default::default()
    };
    let err = edit_session_step(&s, &step("s3"), &remove)
        .err()
        .ok_or("accepted")?;
    assert_eq!(codes(&err), ["not_a_handoff"]);
    Ok(())
}

#[test]
fn handoffs_join_an_earlier_step_to_a_later_one_that_has_not_started() -> TestResult {
    let mut s = session()?;
    set_status(&mut s, "s1", TurnStatus::Done);
    // s1 (done) may feed s3; the new handoff joins the ports the flow editor would.
    let add = |from: &str, to: &str| UpdateSessionStepRequest {
        add_links: Some(vec![StepLinkAdd {
            from_node: node(from),
            to_node: node(to),
            handoff_mode: None,
        }]),
        ..Default::default()
    };
    let edit =
        edit_session_step(&s, &step("s3"), &add("a1", "a4")).map_err(|e| format!("{e:?}"))?;
    let snap = edit.session.launch_snapshot.as_ref().ok_or("no snapshot")?;
    let link = snap
        .flow
        .connections
        .iter()
        .find(|c| c.from_node == node("a1") && c.to_node == node("a4"))
        .ok_or("no link")?;
    assert_eq!(
        (link.from_port.as_str(), link.to_port.as_str()),
        ("text", "prompt")
    );
    // A later step never feeds an earlier one (no circle), a handoff is not added twice, and one
    // into a step that started is refused.
    let err = edit_session_step(&s, &step("s2"), &add("a4", "a2"))
        .err()
        .ok_or("accepted")?;
    assert_eq!(codes(&err), ["not_earlier"]);
    let err = edit_session_step(&s, &step("s2"), &add("a1", "a2"))
        .err()
        .ok_or("accepted")?;
    assert_eq!(codes(&err), ["duplicate"]);
    let err = edit_session_step(&s, &step("s2"), &add("a2", "a3"))
        .err()
        .ok_or("accepted")?;
    assert_eq!(codes(&err), ["not_across"]);
    set_status(&mut s, "s3", TurnStatus::Running);
    let err = edit_session_step(&s, &step("s2"), &add("a3", "a4"))
        .err()
        .ok_or("accepted")?;
    assert_eq!(codes(&err), ["target_started"]);
    Ok(())
}

#[test]
fn a_removed_handoff_takes_its_narrowing_along_and_modes_change() -> TestResult {
    let s = session()?;
    let narrow = UpdateSessionStepRequest {
        inputs: Some(vec![StepInputDef::None {
            source: "a1".to_owned(),
        }]),
        set_handoffs: Some(vec![StepHandoffSet {
            link_id: "e1".to_owned(),
            handoff_mode: HandoffMode::PassThrough,
        }]),
        ..Default::default()
    };
    let edit = edit_session_step(&s, &step("s2"), &narrow).map_err(|e| format!("{e:?}"))?;
    let snap = edit.session.launch_snapshot.as_ref().ok_or("no snapshot")?;
    let e1 = snap
        .flow
        .connections
        .iter()
        .find(|c| c.id == "e1")
        .ok_or("no e1")?;
    assert_eq!(e1.handoff_mode, Some(HandoffMode::PassThrough));
    assert_eq!(
        snap.flow
            .turns
            .get(1)
            .and_then(|t| t.inputs.clone())
            .map(|i| i.len()),
        Some(1)
    );
    let remove = UpdateSessionStepRequest {
        remove_link_ids: Some(vec!["e1".to_owned(), "e2".to_owned()]),
        ..Default::default()
    };
    let edit =
        edit_session_step(&edit.session, &step("s2"), &remove).map_err(|e| format!("{e:?}"))?;
    let snap = edit.session.launch_snapshot.as_ref().ok_or("no snapshot")?;
    assert!(
        snap.flow
            .connections
            .iter()
            .all(|c| c.id != "e1" && c.id != "e2")
    );
    assert_eq!(snap.flow.turns.get(1).and_then(|t| t.inputs.clone()), None);
    // A value that does not reach the step is not narrowed; another step's handoff is not this one's.
    let stray = UpdateSessionStepRequest {
        inputs: Some(vec![StepInputDef::Whole {
            source: "a4".to_owned(),
        }]),
        remove_link_ids: Some(vec!["e0".to_owned()]),
        ..Default::default()
    };
    let err = edit_session_step(&s, &step("s2"), &stray)
        .err()
        .ok_or("accepted")?;
    assert_eq!(codes(&err), ["not_a_handoff", "not_in_reach"]);
    Ok(())
}

#[test]
fn talk_lines_join_two_agents_of_the_step() -> TestResult {
    let s = session()?;
    let add = |from: &str, to: &str| UpdateSessionStepRequest {
        add_talk_lines: Some(vec![StepTalkAdd {
            from_node: node(from),
            to_node: node(to),
            direction: None,
        }]),
        ..Default::default()
    };
    let edit =
        edit_session_step(&s, &step("s2"), &add("a2", "a3")).map_err(|e| format!("{e:?}"))?;
    let snap = edit.session.launch_snapshot.as_ref().ok_or("no snapshot")?;
    let line = snap
        .flow
        .talk_lines
        .as_ref()
        .and_then(|l| l.first())
        .ok_or("no line")?;
    assert_eq!(
        (line.id.as_str(), line.turn_id.as_ref()),
        ("talk_a2_a3", Some(&step("s2")))
    );
    let err = edit_session_step(&edit.session, &step("s2"), &add("a3", "a2"))
        .err()
        .ok_or("accepted")?;
    assert_eq!(codes(&err), ["duplicate"]);
    let err = edit_session_step(&s, &step("s2"), &add("a2", "a4"))
        .err()
        .ok_or("accepted")?;
    assert_eq!(codes(&err), ["not_two_agents"]);
    let remove = UpdateSessionStepRequest {
        remove_talk_line_ids: Some(vec!["talk_a2_a3".to_owned()]),
        ..Default::default()
    };
    let edit =
        edit_session_step(&edit.session, &step("s2"), &remove).map_err(|e| format!("{e:?}"))?;
    let snap = edit.session.launch_snapshot.as_ref().ok_or("no snapshot")?;
    assert_eq!(snap.flow.talk_lines, None);

    // A line of the whole flow that is off is turned on for this step only, not drawn twice.
    let mut off = session()?;
    if let Some(snap) = off.launch_snapshot.as_mut() {
        snap.flow.talk_lines = Some(vec![serde_json::from_value(json!({
            "id": "tl", "from_node": "a3", "to_node": "a2", "enabled": false,
        }))?]);
    }
    let edit =
        edit_session_step(&off, &step("s2"), &add("a2", "a3")).map_err(|e| format!("{e:?}"))?;
    let snap = edit.session.launch_snapshot.as_ref().ok_or("no snapshot")?;
    let lines = snap.flow.talk_lines.as_ref().ok_or("no lines")?;
    assert_eq!(lines.len(), 1);
    let line = lines.first().ok_or("no line")?;
    assert_eq!(line.enabled, None);
    let off_in: Vec<&str> = line
        .step_overrides
        .iter()
        .flatten()
        .map(|o| o.turn_id.as_str())
        .collect();
    assert_eq!(off_in, ["s1", "s3"]);

    // A step it talks in keeps it on; the way asked for is the way it talks.
    let mut on_in_s3 = session()?;
    if let Some(snap) = on_in_s3.launch_snapshot.as_mut() {
        snap.flow.talk_lines = Some(vec![serde_json::from_value(json!({
            "id": "tl", "from_node": "a3", "to_node": "a2", "enabled": false,
            "step_overrides": [{"turn_id": "s3", "enabled": true}],
        }))?]);
    }
    let one_way = UpdateSessionStepRequest {
        add_talk_lines: Some(vec![StepTalkAdd {
            from_node: node("a2"),
            to_node: node("a3"),
            direction: Some(flow_contracts::TalkDirection::OneWay),
        }]),
        ..Default::default()
    };
    let edit = edit_session_step(&on_in_s3, &step("s2"), &one_way).map_err(|e| format!("{e:?}"))?;
    let snap = edit.session.launch_snapshot.as_ref().ok_or("no snapshot")?;
    let lines = snap.flow.talk_lines.as_ref().ok_or("no lines")?;
    let kinds: Vec<_> = lines
        .iter()
        .map(|l| (l.id.as_str(), l.from_node.as_str(), l.direction))
        .collect();
    // On in s3 two ways, it stays so there; a one-way line of s2 is drawn.
    assert_eq!(
        kinds,
        [
            ("tl", "a3", None),
            (
                "talk_a2_a3",
                "a2",
                Some(flow_contracts::TalkDirection::OneWay)
            )
        ]
    );
    let tl = lines.first().ok_or("no line")?;
    let overrides: Vec<_> = (tl.step_overrides.iter().flatten())
        .map(|o| (o.turn_id.as_str(), o.enabled))
        .collect();
    assert_eq!(overrides, [("s3", Some(true))]);
    Ok(())
}

#[test]
fn a_new_handoff_joins_the_ports_the_flow_editor_joins() -> TestResult {
    let doc: serde_json::Value =
        serde_json::from_str(include_str!("../../../../tests/fixtures/link-ports.json"))?;
    let cases = doc
        .get("cases")
        .and_then(|c| c.as_array())
        .ok_or("no cases")?;
    for case in cases {
        let from: flow_contracts::FlowNode = serde_json::from_value(case["from"].clone())?;
        let to: flow_contracts::FlowNode = serde_json::from_value(case["to"].clone())?;
        let want: Option<(String, String)> = serde_json::from_value(case["expect"].clone())?;
        let got = super::link_ports(&from, &to).map(|(o, i)| (o.to_string(), i.to_string()));
        assert_eq!(got, want, "{}", case["name"]);
    }
    Ok(())
}

#[test]
fn a_step_keeps_narrowing_what_the_round_before_hands_it() -> TestResult {
    // Review (r1) takes only the summary of last round's Build (b1), handed over to the next round.
    let agent = |id: &str, step: &str| json!({"node_id": id, "label": id, "agent_id": "agt_x", "turn_id": step, "position": {"x": 0, "y": 0}});
    let step = |id: &str, order: u32, out: &str| json!({"id": id, "order_index": order, "title": id, "description": "", "output_name": out, "output_kind": "Text"});
    let mut review = step("review", 1, "notes");
    review["inputs"] = json!([{"mode": "selected_fields", "source": "b1", "fields": ["summary"]}]);
    let flow: FlowConfigFile = serde_json::from_value(json!({
        "schema_version": 1, "flow_id": "flw_t", "name": "t", "description": "", "is_template": false,
        "engine_class": "TurnRoundFlowEngine",
        "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
        "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
        "turns": [review, step("build", 2, "code")],
        "inputs": [], "loops": [],
        "agents": [agent("r1", "review"), agent("b1", "build")],
        "connections": [
            {"id": "e0", "from_node": "start", "from_port": "out", "to_node": "r1", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
            {"id": "e1", "from_node": "r1", "from_port": "text", "to_node": "b1", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"},
            {"id": "nr", "from_node": "b1", "from_port": "text", "to_node": "r1", "to_port": "feedback", "kind": "Forward", "interaction": "NextRound"},
        ],
        "repeat": {"mode": {"kind": "rounds", "count": 3}},
    }))?;
    let s = session_of(flow)?;
    let rename = UpdateSessionStepRequest {
        output_name: Some("review_notes".to_owned()),
        ..Default::default()
    };
    let edit = edit_session_step(&s, &step_id("review"), &rename).map_err(|e| format!("{e:?}"))?;
    let snap = edit.session.launch_snapshot.as_ref().ok_or("no snapshot")?;
    let kept = snap.flow.turns.first().and_then(|t| t.inputs.clone());
    let summary = StepInputDef::SelectedFields {
        source: "b1".to_owned(),
        fields: vec!["summary".to_owned()],
    };
    assert_eq!(kept, Some(vec![summary]));
    let more = UpdateSessionStepRequest {
        inputs: Some(vec![StepInputDef::SelectedFields {
            source: "b1".to_owned(),
            fields: vec!["summary".to_owned(), "risks".to_owned()],
        }]),
        ..Default::default()
    };
    edit_session_step(&s, &step_id("review"), &more).map_err(|e| format!("{e:?}"))?;
    Ok(())
}
