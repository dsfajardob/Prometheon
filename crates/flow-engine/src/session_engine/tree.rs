//! Rules of a session tree (NESTED-02B): the flows a top session freezes for its tree, the YOLO
//! switches and the folders a child session gets, which pauses a parent's resume lifts, what a
//! flow step does when its child ended, and the rows and sums of a tree.
//!
//! Pure functions over immutable data: the daemon loads the flows and reads the store. Every
//! walk is bounded by [`MAX_CHILD_DEPTH`], [`MAX_TREE_FLOWS`] and [`MAX_CHILDREN_PER_SESSION`].

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};

use flow_contracts::{
    FlowConfigFile, FlowId, FolderAccessMode, FrozenTreeFlow, GateKind, MAX_CHILD_DEPTH,
    MAX_CHILDREN_PER_SESSION, MAX_TREE_FLOWS, NodeId, RunKeyScope, Session, SessionId,
    SessionStatus, SessionTreeResponse, SessionTreeRow, SubFlowFolderAccess, SubFlowYolo,
    TokenUsage, YoloConfig, session_runtime::PauseReason,
};

use crate::subflow_validation::flow_uses;

type Use = (NodeId, FlowId, Option<NonZeroU32>);

fn owned_uses(flow: &FlowConfigFile) -> Vec<Use> {
    (flow_uses(flow).into_iter())
        .map(|(node, flow_id, pinned)| (node.clone(), flow_id.clone(), pinned))
        .collect()
}

/// Every flow the enabled flow steps under `top` run, each `(flow, pinned version)` once and
/// loaded once, in the order a walk level by level meets them: what a top session freezes for
/// its tree when it starts (`SessionLaunchSnapshot.tree_flows`). `load` reads a flow by id and
/// pinned version (`None`: as it is now).
///
/// Refused with the sentence for the person when a flow is not found, when a new flow would sit
/// more than [`MAX_CHILD_DEPTH`] levels below `top`, or when the tree runs more than
/// [`MAX_TREE_FLOWS`] different flows, so at most that many are ever loaded. A flow met again is
/// not read again: naming a circle, and the depth of a flow met on two paths, is
/// `validate_subflow_tree`'s.
pub fn resolve_frozen_tree(
    top: &FlowConfigFile,
    mut load: impl FnMut(&FlowId, Option<NonZeroU32>) -> Option<FlowConfigFile>,
) -> Result<Vec<FrozenTreeFlow>, String> {
    let mut frozen: Vec<FrozenTreeFlow> = Vec::new();
    let mut level = owned_uses(top);
    let mut depth: u32 = 1;
    while !level.is_empty() {
        let mut next = Vec::new();
        for (node, flow_id, pinned) in level {
            if lookup_frozen_flow(&frozen, &flow_id, pinned).is_some() {
                continue;
            }
            if depth > MAX_CHILD_DEPTH {
                return Err(format!(
                    "This flow nests more than {MAX_CHILD_DEPTH} levels of flows; at most {MAX_CHILD_DEPTH} are allowed."
                ));
            }
            if frozen.len() >= MAX_TREE_FLOWS {
                return Err(format!(
                    "This flow runs more than {MAX_TREE_FLOWS} different flows inside it; at most {MAX_TREE_FLOWS} are allowed."
                ));
            }
            let Some(flow) = load(&flow_id, pinned) else {
                return Err(format!(
                    "The flow '{}' that '{}' runs was not found.",
                    flow_id.as_str(),
                    node.0
                ));
            };
            next.extend(owned_uses(&flow));
            frozen.push(FrozenTreeFlow {
                flow_id,
                pinned_version: pinned,
                flow,
            });
        }
        level = next;
        depth = depth.saturating_add(1);
    }
    Ok(frozen)
}

/// The frozen flow of exactly `flow_id` at `pinned` (`None` matches only an unpinned entry).
#[must_use]
pub fn lookup_frozen_flow<'a>(
    frozen: &'a [FrozenTreeFlow],
    flow_id: &FlowId,
    pinned: Option<NonZeroU32>,
) -> Option<&'a FlowConfigFile> {
    (frozen.iter())
        .find(|f| &f.flow_id == flow_id && f.pinned_version == pinned)
        .map(|f| &f.flow)
}

/// The gates a flow step's `SubFlowYolo::On` resolves in its child: every gate YOLO decides.
/// Delivery, limits and "wait for me" always wait for the person.
pub const CHILD_YOLO_ON_GATES: [GateKind; 5] = [
    GateKind::SelectItems,
    GateKind::ApproveOutput,
    GateKind::ApproveCard,
    GateKind::ApproveFix,
    GateKind::NodeHumanReview,
];

/// The YOLO a child session starts with (`CreateSessionRequest.yolo_enabled` and `yolo`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChildYolo {
    pub enabled: bool,
    /// The switches in force while `enabled`; `None` when off.
    pub config: Option<YoloConfig>,
}

/// What YOLO does in the child of a flow step: `None` and `AsSession` take the parent's
/// (`parent_enabled` with its switches in force), `Off` turns it off, and `On` turns it on with
/// [`CHILD_YOLO_ON_GATES`], leaving questions to the child's flow.
#[must_use]
pub fn resolve_child_yolo(
    choice: Option<SubFlowYolo>,
    parent_enabled: bool,
    parent: Option<&YoloConfig>,
) -> ChildYolo {
    match choice.unwrap_or(SubFlowYolo::AsSession) {
        SubFlowYolo::AsSession => ChildYolo {
            enabled: parent_enabled,
            config: parent.filter(|_| parent_enabled).cloned(),
        },
        SubFlowYolo::Off => ChildYolo {
            enabled: false,
            config: None,
        },
        SubFlowYolo::On => ChildYolo {
            enabled: true,
            config: Some(YoloConfig {
                auto_resolve_gates: Some(CHILD_YOLO_ON_GATES.to_vec()),
                auto_answer_questions: None,
            }),
        },
    }
}

/// The folders a child session gets from its parent's `parent`: all of them as they are when the
/// flow step names none, else those it names, each read-only or as writable as the parent's.
/// Refused, with the sentence, for a folder the parent does not have or one it may only read
/// that the step would write in.
pub fn narrow_child_folders(
    parent: &[SubFlowFolderAccess],
    asked: Option<&[SubFlowFolderAccess]>,
) -> Result<Vec<SubFlowFolderAccess>, String> {
    let Some(asked) = asked else {
        return Ok(parent.to_vec());
    };
    (asked.iter())
        .map(|want| {
            let id = &want.folder_id;
            let Some(have) = parent.iter().find(|f| &f.folder_id == id) else {
                return Err(format!(
                    "A flow step may use '{id}', which this session does not have."
                ));
            };
            match (have.access, want.access) {
                (FolderAccessMode::ReadOnly, FolderAccessMode::ReadWrite) => Err(format!(
                    "A flow step may write in '{id}', which this session may only read."
                )),
                (FolderAccessMode::ReadWrite, FolderAccessMode::ReadWrite)
                | (
                    FolderAccessMode::ReadWrite | FolderAccessMode::ReadOnly,
                    FolderAccessMode::ReadOnly,
                ) => Ok(want.clone()),
            }
        })
        .collect()
}

/// A parent's resume resumes `child` too: it is `Paused` because its parent was
/// (`paused_with_parent`), or by a restart of the app or the emergency stop. A child the
/// person paused alone, one held at a limit, a quota or a gate, and one that ended stay as
/// they are.
#[must_use]
pub fn parent_resume_lifts(child: &Session) -> bool {
    let with_parent = (child.child_of.as_ref()).and_then(|link| link.paused_with_parent);
    let by_app = matches!(
        child.pause_reason,
        Some(PauseReason::Restart | PauseReason::EmergencyStop)
    );
    child.status == SessionStatus::Paused && (with_parent == Some(true) || by_app)
}

/// What a flow step does once its child session ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubFlowTerminalAction {
    /// The step returns what the child returned; a stopped child returns with its status and
    /// reason, for the parent's router or break rule.
    Return,
    /// The step fails with this sentence, which names the two ways out.
    Fail(String),
}

/// The step's action for a child that ended with `status` (and `reason`); `None` while the child
/// has not ended.
#[must_use]
pub fn subflow_terminal_action(
    status: SessionStatus,
    reason: Option<&str>,
) -> Option<SubFlowTerminalAction> {
    let ended = match status {
        SessionStatus::Completed | SessionStatus::Stopped | SessionStatus::StoppedAtLimit => {
            return Some(SubFlowTerminalAction::Return);
        }
        SessionStatus::Failed => "failed",
        SessionStatus::Cancelled => "was cancelled",
        SessionStatus::Running
        | SessionStatus::NeedsYou
        | SessionStatus::Pausing
        | SessionStatus::Paused
        | SessionStatus::BetweenRounds
        | SessionStatus::BlockedNeedsYou => return None,
    };
    let why = (reason.map(|r| r.trim().trim_end_matches('.').trim()))
        .filter(|r| !r.is_empty())
        .map_or(String::new(), |r| format!(": {r}"));
    Some(SubFlowTerminalAction::Fail(format!(
        "The session inside {ended}{why}. Go on inside, or start it again."
    )))
}

/// What the store counts for one session of a tree, its own work only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionTreeCounts {
    /// Open gates, questions and held breakpoints.
    pub waiting_count: u32,
    pub cards_count: u32,
    pub tokens: TokenUsage,
    /// It counted no tokens and a CLI left a count out.
    pub tokens_not_reported: bool,
    pub active_ms: u64,
}

/// The tree of `top`: the top session first, then each child after its parent in the order they
/// started, with its own `counts` (zero when missing), and the sums over the rows. Each session
/// is counted once: one listed twice, or not under `top` by its parent links, adds nothing. At
/// most [`MAX_CHILD_DEPTH`] levels and [`MAX_CHILDREN_PER_SESSION`] children of a session are
/// read. No row when `top` is not among `sessions`.
#[must_use]
pub fn build_session_tree_rows(
    top: &SessionId,
    sessions: &[Session],
    counts: &BTreeMap<SessionId, SessionTreeCounts>,
) -> SessionTreeResponse {
    let mut children: BTreeMap<&SessionId, Vec<&Session>> = BTreeMap::new();
    for session in sessions {
        if let Some(link) = &session.child_of {
            children
                .entry(&link.parent_session_id)
                .or_default()
                .push(session);
        }
    }
    for list in children.values_mut() {
        list.sort_by(|a, b| (a.created_at_utc_ms, &a.id).cmp(&(b.created_at_utc_ms, &b.id)));
    }
    let mut stack: Vec<(&Session, u32)> = (sessions.iter())
        .find(|s| &s.id == top)
        .map(|s| (s, 0))
        .into_iter()
        .collect();
    let mut seen = BTreeSet::new();
    let mut tree = SessionTreeResponse {
        top_session_id: top.clone(),
        rows: Vec::new(),
        waiting_count: 0,
        cards_count: 0,
        tokens: TokenUsage::default(),
        active_ms: 0,
    };
    while let Some((session, depth)) = stack.pop() {
        if !seen.insert(&session.id) {
            continue;
        }
        let own = counts.get(&session.id).copied().unwrap_or_default();
        tree.waiting_count = tree.waiting_count.saturating_add(own.waiting_count);
        tree.cards_count = tree.cards_count.saturating_add(own.cards_count);
        tree.tokens = tree.tokens.saturating_add(&own.tokens);
        tree.active_ms = tree.active_ms.saturating_add(own.active_ms);
        let link = session.child_of.as_ref();
        tree.rows.push(SessionTreeRow {
            session_id: session.id.clone(),
            parent_session_id: link.map(|l| l.parent_session_id.clone()),
            parent_node_id: link.map(|l| l.parent_node_id.clone()),
            attempt: link.map(|l| l.attempt),
            round: link.and_then(|l| RunKeyScope::round_in_key_text(&l.parent_run_key)),
            card_code: link.and_then(|l| l.card_code.clone()),
            depth,
            title: session.title.clone(),
            flow_id: session.flow_id.clone(),
            status: session.status,
            waiting_count: own.waiting_count,
            cards_count: own.cards_count,
            tokens: own.tokens,
            tokens_not_reported: own.tokens_not_reported,
            active_ms: own.active_ms,
        });
        if depth >= MAX_CHILD_DEPTH {
            continue;
        }
        let below = children.get(&session.id).map_or(&[][..], Vec::as_slice);
        let cap = usize::try_from(MAX_CHILDREN_PER_SESSION).unwrap_or(usize::MAX);
        let next = depth.saturating_add(1);
        stack.extend(below.iter().take(cap).rev().map(|child| (*child, next)));
    }
    tree
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use flow_contracts::{ChildSessionLink, QuotaStatus, session_runtime::LimitKind};
    use serde_json::{Value, json};

    use super::*;

    /// A flow whose steps run `(flow, pinned version, enabled)`.
    fn flow(id: &str, steps: &[(&str, Option<u32>, bool)]) -> FlowConfigFile {
        let steps: Vec<Value> = (steps.iter().enumerate())
            .map(|(i, (target, pinned, on))| {
                json!({ "node_id": format!("n{i}"), "label": "", "flow_id": target,
                    "pinned_version": pinned, "enabled": on, "output_kind": "Any",
                    "position": { "x": 0, "y": 0 } })
            })
            .collect();
        let node = |n: &str| json!({ "node_id": n, "label": n, "position": { "x": 0, "y": 0 } });
        serde_json::from_value(json!({ "schema_version": 1, "flow_id": id, "name": id,
            "description": "", "is_template": false, "engine_class": "TurnRoundFlowEngine",
            "start_node": node("start"), "end_node": node("end"), "turns": [], "inputs": [],
            "agents": [], "loops": [], "connections": [], "subflow_nodes": steps }))
        .unwrap()
    }

    fn library(id: &FlowId, pinned: Option<NonZeroU32>) -> Option<FlowConfigFile> {
        let on = |target| (target, None, true);
        Some(match (id.as_str(), pinned.map(NonZeroU32::get)) {
            ("a", None) => flow("a", &[on("c")]),
            ("a", Some(2)) => flow("a2", &[]),
            ("b", None) => flow("b", &[on("a")]),
            ("l1", None) => flow("l1", &[on("l2")]),
            ("l2", None) => flow("l2", &[on("l3")]),
            ("l3", None) => flow("l3", &[on("l4")]),
            (w, None) if w.starts_with('w') || w == "c" || w == "l4" => flow(w, &[]),
            _ => return None,
        })
    }

    #[test]
    fn a_tree_freezes_each_flow_and_version_once_within_its_caps() {
        let top = flow(
            "top",
            &[
                ("a", None, true),
                ("a", Some(2), true),
                ("b", None, true),
                ("off", None, false),
            ],
        );
        let mut loads = 0;
        let frozen = resolve_frozen_tree(&top, |id, v| {
            loads += 1;
            library(id, v)
        })
        .unwrap();
        let keys: Vec<_> = (frozen.iter())
            .map(|f| (f.flow_id.as_str(), f.pinned_version.map(NonZeroU32::get)))
            .collect();
        assert_eq!(
            keys,
            [("a", None), ("a", Some(2)), ("b", None), ("c", None)]
        );
        assert_eq!(loads, 4);
        let found = |id: &str, v: Option<u32>| {
            lookup_frozen_flow(&frozen, &FlowId::from(id), v.and_then(NonZeroU32::new))
                .map(|f| f.name.as_str())
        };
        assert_eq!(
            (found("a", None), found("a", Some(2))),
            (Some("a"), Some("a2"))
        );
        assert_eq!((found("a", Some(3)), found("c", Some(1))), (None, None));

        let wide = |n: usize| {
            let names: Vec<String> = (0..n).map(|i| format!("w{i}")).collect();
            let steps: Vec<_> = names.iter().map(|w| (w.as_str(), None, true)).collect();
            flow("top", &steps)
        };
        let cases: [(FlowConfigFile, Result<usize, &str>); 5] = [
            (flow("top", &[("l2", None, true)]), Ok(3)),
            (
                flow("top", &[("l1", None, true)]),
                Err("nests more than 3 levels"),
            ),
            (wide(16), Ok(16)),
            (wide(17), Err("more than 16 different flows")),
            (
                flow("top", &[("gone", None, true)]),
                Err("'gone' that 'n0' runs was not found"),
            ),
        ];
        for (top, want) in cases {
            match (resolve_frozen_tree(&top, library), want) {
                (Ok(got), Ok(n)) => assert_eq!(got.len(), n),
                (Err(got), Err(text)) => assert!(got.contains(text), "{got}"),
                (got, want) => panic!("{got:?} for {want:?}"),
            }
        }
    }

    #[test]
    fn a_child_takes_its_parents_yolo_unless_its_step_says_on_or_off() {
        let parent = YoloConfig {
            auto_resolve_gates: Some(vec![GateKind::ApproveOutput, GateKind::ConfirmDelivery]),
            auto_answer_questions: Some(true),
        };
        let on = YoloConfig {
            auto_resolve_gates: Some(CHILD_YOLO_ON_GATES.to_vec()),
            auto_answer_questions: None,
        };
        let cases = [
            (None, true, true, Some(parent.clone())),
            (
                Some(SubFlowYolo::AsSession),
                true,
                true,
                Some(parent.clone()),
            ),
            (Some(SubFlowYolo::AsSession), false, false, None),
            (Some(SubFlowYolo::Off), true, false, None),
            (Some(SubFlowYolo::On), false, true, Some(on)),
        ];
        for (choice, parent_on, enabled, config) in cases {
            let got = resolve_child_yolo(choice, parent_on, Some(&parent));
            assert_eq!(got, ChildYolo { enabled, config }, "{choice:?} {parent_on}");
        }
        for kind in [
            GateKind::ConfirmDelivery,
            GateKind::LimitDecision,
            GateKind::PreTurnWaitForMe,
        ] {
            assert!(!CHILD_YOLO_ON_GATES.contains(&kind));
        }
    }

    #[test]
    fn a_child_gets_a_subset_of_its_parents_folders_never_wider() {
        use FolderAccessMode::{ReadOnly, ReadWrite};
        let f = |id: &str, access| SubFlowFolderAccess {
            folder_id: id.to_owned(),
            access,
        };
        let parent = [f("fld_rw", ReadWrite), f("fld_ro", ReadOnly)];
        let cases: [(Option<Vec<_>>, Result<Vec<_>, &str>); 5] = [
            (None, Ok(parent.to_vec())),
            (
                Some(vec![f("fld_rw", ReadOnly)]),
                Ok(vec![f("fld_rw", ReadOnly)]),
            ),
            (
                Some(vec![f("fld_ro", ReadOnly), f("fld_rw", ReadWrite)]),
                Ok(vec![f("fld_ro", ReadOnly), f("fld_rw", ReadWrite)]),
            ),
            (
                Some(vec![f("fld_x", ReadOnly)]),
                Err("'fld_x', which this session does not have"),
            ),
            (
                Some(vec![f("fld_ro", ReadWrite)]),
                Err("write in 'fld_ro', which this session may only read"),
            ),
        ];
        for (asked, want) in cases {
            match (narrow_child_folders(&parent, asked.as_deref()), want) {
                (Ok(got), Ok(want)) => assert_eq!(got, want),
                (Err(got), Err(text)) => assert!(got.contains(text), "{got}"),
                (got, want) => panic!("{got:?} for {want:?}"),
            }
        }
    }

    fn session(id: &str, parent: Option<&str>, created: i64) -> Session {
        let mut s: Session = serde_json::from_value(json!({ "id": id, "project_id": null,
            "project_name": "P", "title": id, "brief": "", "status": "Running",
            "yolo_enabled": false, "delivered_round": 0, "current_round": 1,
            "delivery_policy": "Manual", "commit_author_mode": "KeepAgentName",
            "active_turn_id": null, "linked_run_id": null, "turns": [], "cards": [],
            "timeline": [], "assets": [], "created_at_utc_ms": created,
            "updated_at_utc_ms": created }))
        .unwrap();
        s.child_of = parent.map(|p| ChildSessionLink {
            parent_session_id: SessionId(p.to_owned()),
            top_session_id: SessionId("top".to_owned()),
            parent_node_id: NodeId("step".to_owned()),
            parent_run_key: String::new(),
            attempt: NonZeroU32::MIN,
            depth: NonZeroU32::MIN,
            session_path: Vec::new(),
            start_commits: BTreeMap::new(),
            read_only_status: None,
            card_code: None,
            paused_with_parent: None,
            given_values: None,
        });
        s
    }

    #[test]
    fn a_parents_resume_lifts_only_pauses_it_caused_or_the_app_did() {
        use SessionStatus::{Completed, NeedsYou, Paused, Pausing};
        let limit = PauseReason::Limit {
            kind: LimitKind::TokenBudget,
        };
        let quota = PauseReason::Quota {
            status: QuotaStatus::default(),
        };
        let cases = [
            (Paused, Some(PauseReason::User), Some(true), true),
            (Paused, Some(PauseReason::Restart), None, true),
            (Paused, Some(PauseReason::EmergencyStop), Some(false), true),
            (Paused, Some(PauseReason::User), None, false),
            (Paused, Some(PauseReason::User), Some(false), false),
            (Paused, Some(limit), None, false),
            (Paused, Some(quota), None, false),
            (Pausing, Some(PauseReason::User), Some(true), false),
            (NeedsYou, None, Some(true), false),
            (Completed, None, Some(true), false),
        ];
        for (status, reason, mark, lifts) in cases {
            let mut child = session("c", Some("top"), 1);
            child.status = status;
            child.pause_reason = reason.clone();
            if let Some(link) = child.child_of.as_mut() {
                link.paused_with_parent = mark;
            }
            assert_eq!(
                parent_resume_lifts(&child),
                lifts,
                "{status:?} {reason:?} {mark:?}"
            );
        }
    }

    #[test]
    fn a_flow_step_returns_a_child_that_ended_well_or_stopped_and_fails_on_the_rest() {
        use SessionStatus as S;
        let fail = |text: &str| Some(SubFlowTerminalAction::Fail(text.to_owned()));
        let cases = [
            (S::Completed, None, Some(SubFlowTerminalAction::Return)),
            (
                S::Stopped,
                Some("stop here"),
                Some(SubFlowTerminalAction::Return),
            ),
            (S::StoppedAtLimit, None, Some(SubFlowTerminalAction::Return)),
            (
                S::Failed,
                Some(" The CLI crashed. "),
                fail(
                    "The session inside failed: The CLI crashed. Go on inside, or start it again.",
                ),
            ),
            (
                S::Cancelled,
                None,
                fail("The session inside was cancelled. Go on inside, or start it again."),
            ),
        ];
        for (status, reason, want) in cases {
            assert_eq!(subflow_terminal_action(status, reason), want, "{status:?}");
        }
        for status in [
            S::Running,
            S::NeedsYou,
            S::Pausing,
            S::Paused,
            S::BetweenRounds,
            S::BlockedNeedsYou,
        ] {
            assert_eq!(subflow_terminal_action(status, None), None, "{status:?}");
        }
    }

    #[test]
    fn a_tree_lists_each_session_once_and_sums_its_own_numbers() {
        let id = |s: &str| SessionId(s.to_owned());
        let sessions = vec![
            session("c1", Some("top"), 5),
            session("top", None, 1),
            session("g", Some("c1"), 7),
            session("c2", Some("top"), 3),
            session("c1", Some("top"), 5),
            session("other", Some("elsewhere"), 2),
        ];
        let counts = |w, c, i, o, ms| SessionTreeCounts {
            waiting_count: w,
            cards_count: c,
            tokens: TokenUsage {
                input_tokens: i,
                output_tokens: o,
            },
            active_ms: ms,
            tokens_not_reported: false,
        };
        let by_session = BTreeMap::from([
            (id("top"), counts(1, 2, 10, 1, 100)),
            (id("c1"), counts(0, 3, 5, 5, 50)),
            (id("c2"), counts(2, 0, 1, 1, 10)),
            (id("g"), counts(1, 1, 2, 2, 5)),
            (id("other"), counts(9, 9, 9, 9, 9)),
        ]);
        let tree = build_session_tree_rows(&id("top"), &sessions, &by_session);
        let rows: Vec<_> = (tree.rows.iter())
            .map(|r| (r.session_id.0.as_str(), r.depth, r.waiting_count))
            .collect();
        assert_eq!(
            rows,
            [("top", 0, 1), ("c2", 1, 2), ("c1", 1, 0), ("g", 2, 1)]
        );
        assert_eq!(
            (tree.waiting_count, tree.cards_count, tree.active_ms),
            (4, 6, 165)
        );
        assert_eq!(
            (tree.tokens.input_tokens, tree.tokens.output_tokens),
            (18, 9)
        );
        let c1 = &tree.rows[2];
        assert_eq!(c1.parent_session_id, Some(id("top")));
        assert_eq!(
            (c1.parent_node_id.clone(), c1.attempt),
            (Some(NodeId("step".into())), NonZeroU32::new(1))
        );

        assert!(
            build_session_tree_rows(&id("gone"), &sessions, &by_session)
                .rows
                .is_empty()
        );
        let mut wide = vec![session("top", None, 0)];
        wide.extend(
            (0..=MAX_CHILDREN_PER_SESSION).map(|i| session(&format!("k{i}"), Some("top"), 1)),
        );
        let tree = build_session_tree_rows(&id("top"), &wide, &BTreeMap::new());
        assert_eq!(tree.rows.len(), 1 + 200);
    }
}
