//! Pure consultation rules (TALK-02): which talk lines an agent may use in a step, whether one
//! `ask_agent` call may go ahead, and the roster of consultable peers shown in its prompt.
//! No I/O: the daemon supplies the counts it keeps in the workspace store.

use std::{collections::BTreeMap, fmt::Write as _};

use flow_contracts::{FlowTalkLineDef, FlowTurnDef, NodeId, StepId, TalkDirection};

/// How deep consultations may nest: an agent consulted by an agent may consult once more.
pub const MAX_CONSULT_DEPTH: usize = 2;
/// Consultations one invocation may start when its agent sets no `max_consults`.
pub const DEFAULT_MAX_CONSULTS: u32 = 10;
/// Messages a talk line's conversation may hold when the line sets no `max_messages`.
pub const DEFAULT_TALK_MAX_MESSAGES: u32 = 6;

const FINAL_ANSWER_WARNING: &str = "this is the last one, so ask for a final answer";

/// A talk line as one asking agent sees it in one step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedTalkLine {
    pub line_id: String,
    /// With `line_id` this names the conversation: every loop round of the step spends the
    /// same budget, because no round or iteration is part of it.
    pub step_id: Option<StepId>,
    pub peer: NodeId,
    pub purpose: Option<String>,
    pub max_messages: u32,
}

/// The talk line `line` as `asker` may use it in `step`, or `None` when it may not.
///
/// A step with `conversations_allowed: false` closes every line; a line bound to another step
/// does not apply; the step's override wins over the line's own `enabled` and `max_messages`.
/// A zero message budget cannot be written (`max_messages` is non-zero), so `enabled: false`
/// is how a line or a step override turns a line off.
#[must_use]
pub fn resolve_talk_line(
    line: &FlowTalkLineDef,
    step: Option<&FlowTurnDef>,
    asker: &NodeId,
) -> Option<ResolvedTalkLine> {
    if step.is_some_and(|s| s.conversations_allowed == Some(false)) {
        return None;
    }
    if let Some(bound) = &line.turn_id
        && step.is_none_or(|s| &s.id != bound)
    {
        return None;
    }
    let step_override = step.and_then(|s| {
        line.step_overrides
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .find(|o| o.turn_id == s.id)
    });
    let enabled = step_override
        .and_then(|o| o.enabled)
        .or(line.enabled)
        .unwrap_or(true);
    let max_messages = step_override
        .and_then(|o| o.max_messages)
        .or(line.max_messages)
        .map_or(DEFAULT_TALK_MAX_MESSAGES, |n| n.get());
    let forward = asker == &line.from_node;
    let backward = asker == &line.to_node;
    let peer = match line.direction.unwrap_or(TalkDirection::TwoWay) {
        TalkDirection::OneWay if forward => &line.to_node,
        TalkDirection::Reverse if backward => &line.from_node,
        TalkDirection::TwoWay if forward => &line.to_node,
        TalkDirection::TwoWay if backward => &line.from_node,
        TalkDirection::OneWay | TalkDirection::Reverse | TalkDirection::TwoWay => return None,
    };
    (enabled && max_messages > 0 && peer != asker).then(|| ResolvedTalkLine {
        line_id: line.id.clone(),
        step_id: step.map(|s| s.id.clone()),
        peer: peer.clone(),
        purpose: line.purpose.clone(),
        max_messages,
    })
}

/// One `ask_agent` call to be checked.
#[derive(Clone, Copy, Debug)]
pub struct ConsultRequest<'a> {
    /// The agents asking, outermost first; the last one is asking now.
    pub chain: &'a [NodeId],
    pub target: &'a NodeId,
    /// The lines the asking agent may use in this step (see [`resolve_talk_line`]).
    pub lines: &'a [ResolvedTalkLine],
    /// Messages already held by each line's conversation in this step, by line id.
    pub used_messages: &'a BTreeMap<String, u32>,
    /// Consultations this invocation has already started.
    pub consults_started: u32,
    /// The agent's `max_consults`; `None` means [`DEFAULT_MAX_CONSULTS`].
    pub max_consults: Option<u32>,
}

/// A consultation that may go ahead, on this line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsultPermit {
    pub line_id: String,
    pub step_id: Option<StepId>,
    /// It takes the conversation's last message, so the answer must be final.
    pub last_message: bool,
}

/// Why a consultation was refused; [`ConsultRefusal::message`] is what the agent reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConsultRefusal {
    TooDeep,
    Cycle {
        target: NodeId,
    },
    NotListed {
        target: NodeId,
        allowed: Vec<NodeId>,
    },
    InvocationLimit {
        max: u32,
    },
    LimitReached {
        peer: NodeId,
    },
}

impl ConsultRefusal {
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::TooDeep => format!(
                "Consultations go at most {MAX_CONSULT_DEPTH} levels deep: answer from what \
                 you know."
            ),
            Self::Cycle { target } => format!(
                "{target} is already waiting in this consultation: answer from what you know."
            ),
            Self::NotListed { target, allowed } if allowed.is_empty() => {
                format!("You cannot consult {target}: no one can be consulted in this step.")
            }
            Self::NotListed { target, allowed } => {
                let names: Vec<&str> = allowed.iter().map(NodeId::as_str).collect();
                format!(
                    "You cannot consult {target}. You can consult: {}.",
                    names.join(", ")
                )
            }
            Self::InvocationLimit { max } => {
                format!("You have used all {max} consultations of this run: decide on your own.")
            }
            Self::LimitReached { peer } => {
                format!("The conversation with {peer} has no messages left: decide on your own.")
            }
        }
    }
}

/// Checks one consultation against the depth, cycle, roster, per-invocation and per-line
/// message limits, in that order.
///
/// # Errors
/// The first limit the call breaks, as a [`ConsultRefusal`].
pub fn check_consultation_guards(
    req: &ConsultRequest<'_>,
) -> Result<ConsultPermit, ConsultRefusal> {
    if req.chain.len() > MAX_CONSULT_DEPTH {
        return Err(ConsultRefusal::TooDeep);
    }
    if req.chain.contains(req.target) {
        return Err(ConsultRefusal::Cycle {
            target: req.target.clone(),
        });
    }
    let Some(line) = req.lines.iter().find(|l| &l.peer == req.target) else {
        let mut allowed: Vec<NodeId> = req.lines.iter().map(|l| l.peer.clone()).collect();
        allowed.sort();
        allowed.dedup();
        return Err(ConsultRefusal::NotListed {
            target: req.target.clone(),
            allowed,
        });
    };
    let max = req.max_consults.unwrap_or(DEFAULT_MAX_CONSULTS);
    if req.consults_started >= max {
        return Err(ConsultRefusal::InvocationLimit { max });
    }
    let used = req.used_messages.get(&line.line_id).copied().unwrap_or(0);
    if used >= line.max_messages {
        return Err(ConsultRefusal::LimitReached {
            peer: line.peer.clone(),
        });
    }
    Ok(ConsultPermit {
        line_id: line.line_id.clone(),
        step_id: line.step_id.clone(),
        last_message: used.saturating_add(1) >= line.max_messages,
    })
}

/// A peer listed in an agent's prompt.
#[derive(Clone, Copy, Debug)]
pub struct ConsultablePeer<'a> {
    pub name: &'a str,
    pub purpose: Option<&'a str>,
    pub remaining_messages: u32,
}

/// The prompt lines naming the peers an agent may consult, empty when there are none. The rule
/// to decide alone appears only when at least one line still has a message left.
#[must_use]
pub fn format_talk_roster(peers: &[ConsultablePeer<'_>]) -> String {
    if peers.is_empty() {
        return String::new();
    }
    let mut out = String::from("- You can consult with `ask_agent`:");
    for peer in peers {
        let _ = write!(out, "\n  - {}", peer.name.trim());
        if let Some(purpose) = peer.purpose.map(str::trim).filter(|p| !p.is_empty()) {
            let _ = write!(out, " ({purpose})");
        }
        match peer.remaining_messages {
            0 => out.push_str(". No messages left."),
            1 => {
                let _ = write!(out, ". 1 message left: {FINAL_ANSWER_WARNING}.");
            }
            n => {
                let _ = write!(out, ". {n} messages left.");
            }
        }
    }
    if peers.iter().any(|p| p.remaining_messages > 0) {
        out.push_str(
            "\n- A consultation informs your work but does not decide it: when an answer does \
             not settle a question, decide on your own and say so in your brief.",
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::{FlowGraph, FlowId, FlowNode, FlowNodeUiMeta, NodeKind, ValidationError};

    use super::*;
    use crate::validator::validate_authored_flow;

    fn id(raw: &str) -> NodeId {
        NodeId::from(raw)
    }

    fn line(direction: TalkDirection) -> FlowTalkLineDef {
        FlowTalkLineDef {
            id: "t1".to_owned(),
            from_node: id("a"),
            to_node: id("b"),
            direction: Some(direction),
            turn_id: None,
            enabled: None,
            max_messages: NonZeroU32::new(4),
            purpose: Some("API shape".to_owned()),
            step_overrides: None,
        }
    }

    fn step(raw_id: &str, conversations_allowed: Option<bool>) -> FlowTurnDef {
        let mut value = serde_json::json!({
            "id": raw_id, "order_index": 0, "title": "S", "description": ""
        });
        if let Some(allowed) = conversations_allowed {
            value["conversations_allowed"] = allowed.into();
        }
        serde_json::from_value(value).unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn talk_lines_follow_direction_step_switch_and_overrides() {
        let peer = |l: &FlowTalkLineDef, s: Option<&FlowTurnDef>, asker: &str| {
            resolve_talk_line(l, s, &id(asker)).map(|r| (r.peer.to_string(), r.max_messages))
        };
        let pair = |p: &str, n| Some((p.to_owned(), n));
        // (direction, asker, expected peer)
        for (direction, asker, expected) in [
            (TalkDirection::OneWay, "a", pair("b", 4)),
            (TalkDirection::OneWay, "b", None),
            (TalkDirection::Reverse, "a", None),
            (TalkDirection::Reverse, "b", pair("a", 4)),
            (TalkDirection::TwoWay, "a", pair("b", 4)),
            (TalkDirection::TwoWay, "b", pair("a", 4)),
            (TalkDirection::TwoWay, "c", None),
        ] {
            assert_eq!(
                peer(&line(direction), None, asker),
                expected,
                "{direction:?} {asker}"
            );
        }

        let mut l = line(TalkDirection::TwoWay);
        l.step_overrides = Some(vec![
            flow_contracts::TalkLineStepOverride {
                turn_id: StepId::from("s1"),
                enabled: Some(false),
                max_messages: None,
            },
            flow_contracts::TalkLineStepOverride {
                turn_id: StepId::from("s2"),
                enabled: None,
                max_messages: NonZeroU32::new(2),
            },
        ]);
        assert_eq!(peer(&l, Some(&step("s1", None)), "a"), None);
        assert_eq!(peer(&l, Some(&step("s2", None)), "a"), pair("b", 2));
        assert_eq!(peer(&l, Some(&step("s3", None)), "a"), pair("b", 4));
        assert_eq!(peer(&l, Some(&step("s3", Some(false))), "a"), None);
        l.enabled = Some(false);
        assert_eq!(peer(&l, Some(&step("s3", None)), "a"), None);
        l.enabled = None;
        l.turn_id = Some(StepId::from("s2"));
        assert_eq!(peer(&l, Some(&step("s3", None)), "a"), None);
        assert_eq!(peer(&l, Some(&step("s2", None)), "a"), pair("b", 2));
        l.max_messages = None;
        l.step_overrides = None;
        assert_eq!(
            peer(&l, Some(&step("s2", None)), "a"),
            pair("b", DEFAULT_TALK_MAX_MESSAGES)
        );

        // Every loop round of a step resolves to the same conversation, so it shares one budget.
        let s = step("s2", None);
        let round_1 = resolve_talk_line(&l, Some(&s), &id("a"));
        let round_2 = resolve_talk_line(&l, Some(&s), &id("a"));
        assert_eq!(round_1, round_2);
        assert_eq!(round_1.and_then(|r| r.step_id), Some(StepId::from("s2")));
    }

    #[test]
    fn guards_refuse_depth_cycles_unlisted_targets_and_spent_budgets() {
        let lines: Vec<ResolvedTalkLine> = ["b", "c"]
            .into_iter()
            .map(|p| ResolvedTalkLine {
                line_id: format!("t_{p}"),
                step_id: None,
                peer: id(p),
                purpose: None,
                max_messages: 3,
            })
            .collect();
        let check = |chain: &[&str], target: &str, used: u32, started: u32| {
            let chain: Vec<NodeId> = chain.iter().map(|c| id(c)).collect();
            let used = BTreeMap::from([("t_b".to_owned(), used)]);
            check_consultation_guards(&ConsultRequest {
                chain: &chain,
                target: &id(target),
                lines: &lines,
                used_messages: &used,
                consults_started: started,
                max_consults: None,
            })
        };
        let permit = |last| {
            Ok(ConsultPermit {
                line_id: "t_b".to_owned(),
                step_id: None,
                last_message: last,
            })
        };
        assert_eq!(check(&["a"], "b", 0, 0), permit(false));
        assert_eq!(check(&["x", "a"], "b", 2, 9), permit(true));
        assert_eq!(
            check(&["x", "y", "a"], "b", 0, 0),
            Err(ConsultRefusal::TooDeep)
        );
        assert_eq!(
            check(&["b", "a"], "b", 0, 0),
            Err(ConsultRefusal::Cycle { target: id("b") })
        );
        let unlisted = check(&["a"], "d", 0, 0);
        assert_eq!(
            unlisted,
            Err(ConsultRefusal::NotListed {
                target: id("d"),
                allowed: vec![id("b"), id("c")]
            })
        );
        assert!(unlisted.is_err_and(|r| r.message().ends_with("You can consult: b, c.")));
        assert_eq!(
            check(&["a"], "b", 0, DEFAULT_MAX_CONSULTS),
            Err(ConsultRefusal::InvocationLimit { max: 10 })
        );
        let spent = check(&["a"], "b", 3, 0);
        assert_eq!(spent, Err(ConsultRefusal::LimitReached { peer: id("b") }));
        assert!(spent.is_err_and(|r| r.message().contains("no messages left")));
    }

    #[test]
    fn roster_lists_budgets_and_warns_on_the_last_message() {
        let peer = |name, remaining_messages| ConsultablePeer {
            name,
            purpose: (name == "Reviewer").then_some("API shape"),
            remaining_messages,
        };
        assert_eq!(format_talk_roster(&[]), "");
        let roster = format_talk_roster(&[peer("Reviewer", 3), peer("QA", 1), peer("PM", 0)]);
        assert!(roster.contains("- Reviewer (API shape). 3 messages left."));
        assert!(roster.contains("- QA. 1 message left: this is the last one, so ask for a final"));
        assert!(roster.contains("- PM. No messages left."));
        assert!(roster.contains("decide on your own"));
        let spent = format_talk_roster(&[peer("PM", 0)]);
        assert!(spent.contains("No messages left.") && !spent.contains("decide on your own"));
    }

    #[test]
    fn validator_refuses_owned_paths_outside_the_workspace() {
        let node = |raw: &str, owned: &[&str]| FlowNode {
            id: id(raw),
            label: raw.to_owned(),
            position: flow_contracts::NodePosition::default(),
            kind: NodeKind::Start {},
            inputs: Vec::new(),
            outputs: Vec::new(),
            ui_meta: Some(FlowNodeUiMeta {
                owned_paths: Some(owned.iter().map(|p| (*p).to_owned()).collect()),
                ..FlowNodeUiMeta::default()
            }),
        };
        let graph = |nodes| FlowGraph {
            id: FlowId::from("flw_owned"),
            name: "Owned".to_owned(),
            description: String::new(),
            nodes,
            edges: Vec::new(),
            ui_meta: None,
        };
        assert_eq!(
            validate_authored_flow(&graph(vec![node("a", &["src", "."])])),
            Ok(())
        );
        assert_eq!(
            validate_authored_flow(&graph(vec![node("a", &["src", "../up", "/etc", " "])])),
            Err(["../up", "/etc", " "]
                .into_iter()
                .map(|p| ValidationError::InvalidOutputGlob {
                    node_id: id("a"),
                    pattern: p.to_owned(),
                })
                .collect())
        );
    }
}
