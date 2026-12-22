//! Replay safety: which recorded work a repeated run of a session's unit takes again, and when a
//! text is too long for a brief. Pure (HC7): the daemon reads the rows and writes the files.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

use flow_contracts::{
    Blake3Hash, EdgeKind, FlowEdge, FlowGraph, FlowNode, FlowValue, NodeExecutionSnapshot, NodeId,
    NodeKind, NodeRunStatus, PortId, QuotaStatus, RunKey, RunKeyScope, TokenUsage, ports,
};
use serde_json::{Value, json};

use crate::{
    coordinator::loop_body_nodes_map,
    disabled_effects::is_disabled,
    executors::{build_broadcast_outputs, is_visual_only_kind},
    session_engine::recovery::CONTINUATION_PORT,
};

/// The longest text, in characters (`str::chars`), pasted into a brief.
pub const HANDOFF_INLINE_MAX_CHARS: usize = 12_000;

/// A recorded node of earlier work: a row of `node_runs` with its key's text and its hash.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordedOutput {
    pub run_key: String,
    pub handoff_hash: Blake3Hash,
    pub node: NodeExecutionSnapshot,
}

/// How a text reaches an agent: pasted into its brief, or whole in a file of this name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HandoffPayload {
    Inline(String),
    File { file_name: String, text: String },
}

/// The BLAKE3 hash of what a node is handed: its port values but the continuation port, and the
/// words its work was asked with (always in one order, an absent one as `""`). It hashes bytes
/// built here, never a serializer's: ports sorted, each value as its JSON tree with object keys
/// sorted, an integer by its digits, a float by its IEEE-754 bits (`1` and `1.0` differ, as in
/// the stored JSON), every text and list tagged and length-prefixed (so `("ab", "c")` and
/// `("a", "bc")` differ, and so do a value and a word).
#[must_use]
pub fn handoff_hash(inputs: &BTreeMap<PortId, FlowValue>, asked_with: &[&str]) -> Blake3Hash {
    let mut h = blake3::Hasher::new();
    let kept = |(port, _): &(&PortId, &FlowValue)| port.as_str() != CONTINUATION_PORT;
    let handed: Vec<_> = inputs.iter().filter(kept).collect();
    put(&mut h, b"handoff.v1", &len(handed.len()));
    for (port, value) in handed {
        // A workspace whose folder is not UTF-8 cannot be serialized: its debug text stands in.
        let tree =
            serde_json::to_value(value).unwrap_or_else(|_| json!({ "?": format!("{value:?}") }));
        put(&mut h, b"p", port.as_str().as_bytes());
        put_json(&mut h, &tree);
    }
    put(&mut h, b"w", &len(asked_with.len()));
    for word in asked_with {
        put(&mut h, b"s", word.as_bytes());
    }
    Blake3Hash::new(h.finalize().to_hex().to_string())
}

fn put(h: &mut blake3::Hasher, tag: &[u8], bytes: &[u8]) {
    h.update(tag).update(&len(bytes.len())).update(bytes);
}

/// A length as 8 bytes on every platform.
fn len(n: usize) -> [u8; 8] {
    u64::try_from(n).unwrap_or(u64::MAX).to_le_bytes()
}

fn put_json(h: &mut blake3::Hasher, json: &Value) {
    match json {
        Value::Null => put(h, b"n", b""),
        Value::Bool(b) => put(h, b"b", &[u8::from(*b)]),
        Value::Number(n) => match n.as_f64().filter(|_| n.is_f64()) {
            Some(float) => put(h, b"f", &float.to_bits().to_le_bytes()),
            None => put(h, b"i", n.to_string().as_bytes()),
        },
        Value::String(s) => put(h, b"s", s.as_bytes()),
        Value::Array(items) => {
            put(h, b"a", &len(items.len()));
            items.iter().for_each(|item| put_json(h, item));
        }
        Value::Object(map) => {
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            put(h, b"o", &len(entries.len()));
            for (key, item) in entries {
                put(h, b"k", key.as_bytes());
                put_json(h, item);
            }
        }
    }
}

/// The newest row (`recorded` is newest first) of `key`'s text whose node succeeded and was
/// handed what hashes to `handoff`; none for a `disabled` node, though it was recorded. Nothing
/// of the agent is in the key or the hash: an edited agent still takes its row.
#[must_use]
pub fn lookup_reusable_output<'a>(
    recorded: &'a [RecordedOutput],
    key: &RunKey,
    handoff: &Blake3Hash,
    disabled: bool,
) -> Option<&'a RecordedOutput> {
    let text = key.to_string();
    let same = |r: &&RecordedOutput| r.run_key == text && r.handoff_hash == *handoff;
    let mut rows = recorded.iter().filter(same);
    rows.find(|r| succeeded(r) && r.node.node_id == key.node_id && !disabled)
}

fn succeeded(row: &RecordedOutput) -> bool {
    row.node.status == NodeRunStatus::Succeeded
}

/// The nodes of `slice` a repeated run of `scope`'s work takes from `recorded` (newest first)
/// instead of running: the snapshots to seed (`RunCheckpoint::completed`).
///
/// A node is taken when it is on, its feeders are taken, no connection into it has a condition
/// and [`lookup_reusable_output`] finds a row for its key (iteration 1) and the hash of what it
/// would be handed now; nothing after a node not taken is. With `after_failure` the step's last
/// nodes (read by no other node; a loop read by none outside it) are not. A loop is taken whole
/// or not at all, no hash compared inside: a row of its controller has the hash of what it is
/// handed now and one a break reason, each node has a row (the last iteration's is seeded) and
/// no key was recorded twice (two runs never mix). `Start` and `Input` nodes are taken as their
/// executors leave them, so a taken node they feed is not started again; nothing is returned
/// when no recorded node is taken.
#[must_use]
pub fn plan_reuse(
    slice: &FlowGraph,
    scope: &RunKeyScope,
    asked_with: &[&str],
    recorded: &[RecordedOutput],
    after_failure: bool,
) -> BTreeMap<NodeId, NodeExecutionSnapshot> {
    let mut nodes: BTreeMap<_, _> = slice.nodes.iter().map(|n| (&n.id, n)).collect();
    nodes.retain(|_, n| !is_visual_only_kind(&n.kind));
    let inside =
        |e: &&FlowEdge| nodes.contains_key(&e.source_node) && nodes.contains_key(&e.target_node);
    let edges = slice.edges.iter().filter(inside).collect();
    let units = units(slice, &nodes);
    let resolved = BTreeMap::new();
    let mut walk = Walk {
        nodes,
        edges,
        scope,
        asked_with,
        recorded,
        resolved,
    };
    let (mut taken, mut any_recorded, mut progressed) = (BTreeMap::new(), false, true);
    while progressed {
        progressed = false;
        for (controller, members) in &units {
            let outside = |e: &&FlowEdge| !members.contains(&e.source_node);
            let feeds = |e: &&FlowEdge| members.contains(&e.target_node) && outside(e);
            // For each feeder: `None` while undecided, `Some(None)` when it is not taken.
            let state = |e: &&FlowEdge| feeds(e).then(|| walk.resolved.get(&e.source_node));
            let states: Vec<_> = walk.edges.iter().filter_map(state).collect();
            if members.iter().any(|m| walk.resolved.contains_key(m)) || states.contains(&None) {
                continue;
            }
            progressed = true;
            let fed = !states.contains(&Some(&None));
            let outcome = walk.take(controller.as_ref(), members, after_failure);
            let Some((snapshots, recorded_work)) = outcome.filter(|_| fed) else {
                walk.resolved
                    .extend(members.iter().map(|m| (m.clone(), None)));
                continue;
            };
            any_recorded |= recorded_work;
            for snap in snapshots {
                let id = snap.node_id.clone();
                walk.resolved.insert(id.clone(), Some(snap.outputs.clone()));
                taken.insert(id, snap);
            }
        }
    }
    if any_recorded { taken } else { BTreeMap::new() }
}

type Units = Vec<(Option<NodeId>, BTreeSet<NodeId>)>;

/// What the walk decides on: each outermost loop with its body, and each node outside every
/// loop. A loop's node never stands alone, so one an outermost body misses is never taken.
fn units(slice: &FlowGraph, nodes: &BTreeMap<&NodeId, &FlowNode>) -> Units {
    let bodies = loop_body_nodes_map(slice);
    let nested: BTreeSet<&NodeId> = bodies.values().flatten().collect();
    let mut units = Units::new();
    for (controller, body) in bodies.iter().filter(|(c, _)| !nested.contains(c)) {
        let members = body.iter().chain([controller]).cloned().collect();
        units.push((Some(controller.clone()), members));
    }
    let alone = |id: &&&NodeId| !bodies.contains_key(**id) && !nested.contains(**id);
    for id in nodes.keys().filter(alone) {
        units.push((None, BTreeSet::from([(*id).clone()])));
    }
    units
}

type Outputs = BTreeMap<PortId, FlowValue>;

struct Walk<'a> {
    nodes: BTreeMap<&'a NodeId, &'a FlowNode>,
    edges: Vec<&'a FlowEdge>,
    scope: &'a RunKeyScope,
    asked_with: &'a [&'a str],
    recorded: &'a [RecordedOutput],
    /// The outputs of each node decided so far; `None` for a node that is not taken.
    resolved: BTreeMap<NodeId, Option<Outputs>>,
}

impl Walk<'_> {
    /// A unit's snapshots, and whether it holds recorded work; `None` when it is not taken.
    fn take(
        &self,
        controller: Option<&NodeId>,
        members: &BTreeSet<NodeId>,
        after_failure: bool,
    ) -> Option<(Vec<NodeExecutionSnapshot>, bool)> {
        let node = |m: &NodeId| self.nodes.get(m).copied();
        let nodes: Vec<&FlowNode> = members.iter().map(node).collect::<Option<_>>()?;
        if nodes.iter().any(|n| is_disabled(n)) {
            return None;
        }
        if let [node] = nodes.as_slice()
            && let Some(snap) = source_snapshot(node)
        {
            return Some((vec![snap], false));
        }
        let (mut read, mut read_outside) = (BTreeSet::new(), false);
        for e in self.edges.iter().filter(|e| e.source_node != e.target_node) {
            read.insert(&e.source_node);
            read_outside |= members.contains(&e.source_node) && !members.contains(&e.target_node);
        }
        if after_failure && !(read_outside && members.iter().all(|m| read.contains(m))) {
            return None;
        }
        let snapshots = match (controller, nodes.as_slice()) {
            (Some(controller), _) => self.take_loop(controller, members)?,
            (None, [node]) => {
                let (key, handed) = (self.scope.node_key(&node.id, 1), self.handed(&node.id)?);
                let hash = handoff_hash(&handed, self.asked_with);
                let row = lookup_reusable_output(self.recorded, &key, &hash, false)?;
                vec![row.node.clone()]
            }
            (None, _) => return None,
        };
        Some((snapshots, true))
    }

    fn take_loop(
        &self,
        controller: &NodeId,
        members: &BTreeSet<NodeId>,
    ) -> Option<Vec<NodeExecutionSnapshot>> {
        let own_key = |r: &RecordedOutput| {
            let key = self.scope.node_key(&r.node.node_id, r.node.iteration);
            r.run_key == key.to_string()
        };
        let in_loop =
            |r: &&RecordedOutput| succeeded(r) && members.contains(&r.node.node_id) && own_key(r);
        let mut rows: Vec<&RecordedOutput> = self.recorded.iter().filter(in_loop).collect();
        let mut keys = BTreeSet::new();
        if !rows.iter().all(|r| keys.insert(r.run_key.as_str())) {
            return None;
        }
        rows.sort_by_key(|r| Reverse(r.node.iteration));
        let door = handoff_hash(&self.handed(controller)?, self.asked_with);
        let mine = |r: &&&RecordedOutput| r.node.node_id == *controller;
        let entered = rows.iter().filter(mine).any(|r| r.handoff_hash == door);
        let ended = |r: &&&RecordedOutput| mine(r) && r.node.break_reason.is_some();
        let mut snapshots = vec![rows.iter().find(ended).filter(|_| entered)?.node.clone()];
        for member in members.iter().filter(|m| *m != controller) {
            let last = rows.iter().find(|r| r.node.node_id == *member)?;
            snapshots.push(last.node.clone());
        }
        Some(snapshots)
    }

    /// What `node` would be handed now, gathered as `FlowCoordinator::collect_forward_inputs`
    /// does; `None` when a feeder is not taken or a connection into it has a condition.
    fn handed(&self, node: &NodeId) -> Option<Outputs> {
        let mut inputs = Outputs::new();
        let into = |e: &&&FlowEdge| e.target_node == *node && e.kind == EdgeKind::Forward;
        for edge in self.edges.iter().filter(into) {
            let when = edge.when.as_deref().is_some_and(|w| !w.trim().is_empty());
            if when || edge.is_default == Some(true) {
                return None;
            }
            let outputs = self.resolved.get(&edge.source_node)?.as_ref()?;
            let source = &self.nodes.get(&edge.source_node)?.kind;
            // An ended loop keeps `continue` quiet and hands its exit on any other port.
            let port = match (source, edge.source_port.as_str()) {
                (NodeKind::LoopController { .. }, ports::LOOP_CONTINUE) => continue,
                (NodeKind::LoopController { .. }, p @ ports::LOOP_BREAK_REASON) => p,
                (NodeKind::LoopController { .. }, _) => ports::LOOP_EXIT,
                (_, port) => port,
            };
            let value = outputs.get(&PortId::from(port)).cloned();
            let value = value.unwrap_or(FlowValue::Skip);
            // A skip never covers what a port holds; the workspace port keeps its first value.
            let workspace = edge.target_port.as_str() == ports::HARNESS_IN_WORKSPACE
                && matches!(value, FlowValue::Workspace(_));
            let keep = |held: &FlowValue| value.is_skip() || (workspace && !held.is_skip());
            if !inputs.get(&edge.target_port).is_some_and(keep) {
                inputs.insert(edge.target_port.clone(), value);
            }
        }
        Some(inputs)
    }
}

/// A `Start` or `Input` node as its executor leaves it (`StartExecutor`, `InputExecutor`).
fn source_snapshot(node: &FlowNode) -> Option<NodeExecutionSnapshot> {
    let (port, value) = if let NodeKind::Input { value } = &node.kind {
        (ports::INPUT_OUT, value.clone())
    } else if matches!(node.kind, NodeKind::Start {}) {
        (ports::START_OUT, FlowValue::Text("start".to_owned()))
    } else {
        return None;
    };
    Some(NodeExecutionSnapshot {
        node_id: node.id.clone(),
        status: NodeRunStatus::Succeeded,
        iteration: 1,
        token_usage: TokenUsage::default(),
        quota_status: QuotaStatus::default(),
        break_reason: None,
        outputs: build_broadcast_outputs(node, PortId::from(port), &value),
        log_asset: None,
        error: None,
        composed_prompt: None,
    })
}

/// A text of at most [`HANDOFF_INLINE_MAX_CHARS`] characters stays inline; a longer one becomes
/// the file `<port>.md` with the whole text. A port id that is not a safe file name (empty, over
/// 64 characters, a character but an ASCII letter, digit, `_`, `-` or `.`, a `..`, a first one
/// but a letter or digit, a name Windows reserves such as `con`) becomes `_<its first 48
/// characters, all but letters and digits as _>_<8 hex of its BLAKE3 hash>`: no `/`, `\`, `..`,
/// leading `-` or control character reaches a path, and it never equals a safe id's name.
#[must_use]
pub fn prepare_handoff_payload(port: &PortId, text: &str) -> HandoffPayload {
    if text.chars().nth(HANDOFF_INLINE_MAX_CHARS).is_none() {
        return HandoffPayload::Inline(text.to_owned());
    }
    let id = port.as_str();
    let stem = id.split('.').next().unwrap_or(id).to_ascii_uppercase();
    let digit = |c: char| c.is_ascii_digit();
    let device = |p: &str| stem.len() == 4 && stem.starts_with(p) && stem.ends_with(digit);
    let reserved =
        ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) || device("COM") || device("LPT");
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
    let first = |c: char| c.is_ascii_alphanumeric();
    let safe =
        id.len() <= 64 && id.starts_with(first) && id.chars().all(plain) && !id.contains("..");
    let name = if safe && !reserved {
        id.to_owned()
    } else {
        let underscore = |c: char| if first(c) { c } else { '_' };
        let kept: String = id.chars().take(48).map(underscore).collect();
        let hash = blake3::hash(id.as_bytes()).to_hex();
        format!("_{kept}_{}", hash.get(..8).unwrap_or_default())
    };
    let (file_name, text) = (format!("{name}.md"), text.to_owned());
    HandoffPayload::File { file_name, text }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::{
        AgentId, BreakReason, FlowId, FlowNodeUiMeta, LoopPolicy, NodePosition, SessionId, TurnId,
    };
    use serde_json::json;

    use super::*;

    const WORDS: [&str; 2] = ["", ""];

    fn scope() -> RunKeyScope {
        RunKeyScope {
            session_id: SessionId::new("ses_1"),
            round: 1,
            turn_id: TurnId::new("trn_1"),
            card_id: None,
            revision: NonZeroU32::MIN,
        }
    }

    fn text(s: &str) -> FlowValue {
        FlowValue::Text(s.to_owned())
    }

    fn map(pairs: &[(&str, FlowValue)]) -> Outputs {
        (pairs.iter())
            .map(|(p, v)| (PortId::from(*p), v.clone()))
            .collect()
    }

    fn out(v: &str) -> Outputs {
        map(&[("out", text(v))])
    }

    fn agent(id: &str, parent_loop: Option<&str>) -> FlowNode {
        let kind = NodeKind::Agent {
            agent_id: Some(AgentId::new(format!("agt_{id}"))),
            overrides: None,
            output_globs: Vec::new(),
            required_output: None,
        };
        let ui_meta = parent_loop.map(|l| FlowNodeUiMeta {
            parent_loop_id: Some(NodeId::from(l)),
            ..FlowNodeUiMeta::default()
        });
        FlowNode {
            kind,
            ui_meta,
            ..input(id, "")
        }
    }

    fn input(id: &str, value: &str) -> FlowNode {
        FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            position: NodePosition::default(),
            kind: NodeKind::Input { value: text(value) },
            inputs: Vec::new(),
            outputs: Vec::new(),
            ui_meta: None,
        }
    }

    /// A forward connection from `src`'s `port` to the port of `dst` named after `src`.
    fn edge(src: &str, port: &str, dst: &str) -> FlowEdge {
        FlowEdge {
            id: format!("{src}.{port}-{dst}"),
            source_node: NodeId::from(src),
            source_port: PortId::from(port),
            target_node: NodeId::from(dst),
            target_port: PortId::from(src),
            kind: EdgeKind::Forward,
            interaction: None,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        }
    }

    fn graph(nodes: Vec<FlowNode>, edges: &[(&str, &str, &str)]) -> FlowGraph {
        FlowGraph {
            id: FlowId::from("flw_1"),
            name: String::new(),
            description: String::new(),
            nodes,
            edges: edges.iter().map(|(s, p, d)| edge(s, p, d)).collect(),
            ui_meta: None,
        }
    }

    /// The row of `node` at `iteration` under [`scope`], handed `handed`, returning `outputs`.
    fn row(node: &str, iteration: u32, handed: &Outputs, outputs: Outputs) -> RecordedOutput {
        RecordedOutput {
            run_key: scope().node_key(&NodeId::from(node), iteration).to_string(),
            handoff_hash: handoff_hash(handed, &WORDS),
            node: NodeExecutionSnapshot {
                node_id: NodeId::from(node),
                status: NodeRunStatus::Succeeded,
                iteration,
                token_usage: TokenUsage::default(),
                quota_status: QuotaStatus::default(),
                break_reason: None,
                outputs,
                log_asset: None,
                error: None,
                composed_prompt: None,
            },
        }
    }

    fn taken(slice: &FlowGraph, rows: &[RecordedOutput], after_failure: bool) -> Vec<String> {
        let plan = plan_reuse(slice, &scope(), &WORDS, rows, after_failure);
        plan.into_keys().map(|id| id.0).collect()
    }

    /// `spec` → `a` → `b` → `c`, with the rows of a first try that was handed `v1`.
    fn chain(spec: &str) -> (FlowGraph, Vec<RecordedOutput>) {
        let nodes = vec![
            input("spec", spec),
            agent("a", None),
            agent("b", None),
            agent("c", None),
        ];
        let slice = graph(
            nodes,
            &[("spec", "out", "a"), ("a", "out", "b"), ("b", "out", "c")],
        );
        let rows = vec![
            row("a", 1, &map(&[("spec", text("v1"))]), out("a1")),
            row("b", 1, &map(&[("a", text("a1"))]), out("b1")),
            row("c", 1, &map(&[("b", text("b1"))]), out("c1")),
        ];
        (slice, rows)
    }

    #[test]
    fn the_handoff_hash_ignores_map_order_and_the_continuation_and_sees_every_change() {
        let mut object = serde_json::Map::new();
        object.insert("b".to_owned(), json!(1));
        object.insert("a".to_owned(), json!([1.5, null, true]));
        let mut first = map(&[("p", text("x"))]);
        first.insert(PortId::from("q"), FlowValue::Json(Value::Object(object)));
        let mut second = map(&[(
            "q",
            FlowValue::Json(json!({"a": [1.5, null, true], "b": 1})),
        )]);
        second.insert(PortId::from("p"), text("x"));
        let hash = |inputs: &Outputs, words: &[&str]| handoff_hash(inputs, words);
        assert_eq!(
            hash(&first, &["fix", "more"]),
            hash(&second, &["fix", "more"])
        );
        let mut resumed = first.clone();
        resumed.insert(
            PortId::from(CONTINUATION_PORT),
            FlowValue::Json(json!({"go": 1})),
        );
        assert_eq!(hash(&resumed, &WORDS), hash(&first, &WORDS));

        let two = |a: &str, b: &str| map(&[("p", text(a)), ("q", text(b))]);
        let x = map(&[("p", text("x"))]);
        let number = |n: Value| map(&[("p", FlowValue::Json(n))]);
        let differ = [
            (hash(&x, &[]), hash(&map(&[("p", text("y"))]), &[])),
            (hash(&first, &["fix", ""]), hash(&first, &["fit", ""])),
            (hash(&two("ab", "c"), &[]), hash(&two("a", "bc"), &[])),
            (
                hash(&Outputs::new(), &["ab", "c"]),
                hash(&Outputs::new(), &["a", "bc"]),
            ),
            (hash(&x, &[]), hash(&Outputs::new(), &["p", "x"])),
            (hash(&number(json!(1)), &[]), hash(&number(json!(1.0)), &[])),
        ];
        for (i, (a, b)) in differ.iter().enumerate() {
            assert_ne!(a, b, "case {i}");
        }
    }

    #[test]
    fn the_newest_row_of_the_same_key_and_handoff_is_found_and_never_for_a_disabled_node() {
        let handed = map(&[("spec", text("v1"))]);
        let rows = [
            row("a", 1, &handed, out("newer")),
            row("a", 1, &handed, out("older")),
        ];
        let (key, hash) = (
            scope().node_key(&NodeId::from("a"), 1),
            handoff_hash(&handed, &WORDS),
        );
        let found = lookup_reusable_output(&rows, &key, &hash, false);
        assert_eq!(found.map(|r| &r.node.outputs), Some(&out("newer")));
        assert_eq!(lookup_reusable_output(&rows, &key, &hash, true), None);
        let other_revision = RunKeyScope {
            revision: NonZeroU32::MAX,
            ..scope()
        };
        let other = other_revision.node_key(&NodeId::from("a"), 1);
        assert_eq!(lookup_reusable_output(&rows, &other, &hash, false), None);
        assert_eq!(
            lookup_reusable_output(&rows, &key, &handoff_hash(&handed, &["fix", ""]), false),
            None
        );
    }

    #[test]
    fn recorded_work_is_taken_also_after_its_agent_was_edited_but_not_after_a_change() {
        let (mut slice, rows) = chain("v1");
        assert_eq!(taken(&slice, &rows, false), ["a", "b", "c", "spec"]);
        let plan = plan_reuse(&slice, &scope(), &WORDS, &rows, false);
        assert_eq!(
            plan.get(&NodeId::from("b")).map(|s| &s.outputs),
            Some(&out("b1"))
        );
        assert_eq!(
            plan.get(&NodeId::from("spec")).map(|s| &s.outputs),
            Some(&map(&[("out", text("v1"))]))
        );
        let edited = NodeKind::Agent {
            agent_id: Some(AgentId::new("agt_other")),
            overrides: None,
            output_globs: vec!["*.md".to_owned()],
            required_output: None,
        };
        slice.nodes[1] = FlowNode {
            kind: edited,
            label: "edited".to_owned(),
            ..agent("a", None)
        };
        assert_eq!(taken(&slice, &rows, false), ["a", "b", "c", "spec"]);

        let (changed_entry, rows) = chain("v2");
        assert!(taken(&changed_entry, &rows, false).is_empty());
        assert!(plan_reuse(&slice, &scope(), &["fix the tests", ""], &rows, false).is_empty());
        let mut b_was_handed_else = rows.clone();
        b_was_handed_else[1] = row("b", 1, &map(&[("a", text("a0"))]), out("b1"));
        assert_eq!(taken(&slice, &b_was_handed_else, false), ["a", "spec"]);
    }

    #[test]
    fn a_disabled_node_in_the_middle_is_not_taken_nor_anything_after_it() {
        let (mut slice, rows) = chain("v1");
        slice.nodes[2].ui_meta = Some(FlowNodeUiMeta {
            enabled: Some(false),
            ..FlowNodeUiMeta::default()
        });
        assert_eq!(taken(&slice, &rows, false), ["a", "spec"]);
    }

    #[test]
    fn after_a_failure_the_last_nodes_run_again_and_the_ones_before_them_do_not() {
        let (slice, rows) = chain("v1");
        assert_eq!(taken(&slice, &rows, true), ["a", "b", "spec"]);
        let nodes = vec![
            input("spec", "v1"),
            agent("a", None),
            agent("l1", None),
            agent("l2", None),
        ];
        let fork = graph(
            nodes,
            &[("spec", "out", "a"), ("a", "out", "l1"), ("a", "out", "l2")],
        );
        let a_out = map(&[("a", text("a1"))]);
        let rows = [
            rows[0].clone(),
            row("l1", 1, &a_out, out("x")),
            row("l2", 1, &a_out, out("y")),
        ];
        assert_eq!(taken(&fork, &rows, false), ["a", "l1", "l2", "spec"]);
        assert_eq!(taken(&fork, &rows, true), ["a", "spec"]);
    }

    #[test]
    fn a_diamond_takes_its_unchanged_branch_and_not_the_join() {
        let diamond = |y: &str| {
            let nodes = vec![
                input("in1", "x"),
                input("in2", y),
                agent("b1", None),
                agent("b2", None),
                agent("j", None),
            ];
            graph(
                nodes,
                &[
                    ("in1", "out", "b1"),
                    ("in2", "out", "b2"),
                    ("b1", "out", "j"),
                    ("b2", "out", "j"),
                ],
            )
        };
        let rows = [
            row("b1", 1, &map(&[("in1", text("x"))]), out("b1")),
            row("b2", 1, &map(&[("in2", text("y1"))]), out("b2")),
            row(
                "j",
                1,
                &map(&[("b1", text("b1")), ("b2", text("b2"))]),
                out("j"),
            ),
        ];
        assert_eq!(
            taken(&diamond("y1"), &rows, false),
            ["b1", "b2", "in1", "in2", "j"]
        );
        assert_eq!(taken(&diamond("y2"), &rows, false), ["b1", "in1", "in2"]);
    }

    #[test]
    fn a_loop_is_taken_whole_or_not_at_all() {
        let policy = LoopPolicy {
            max_iterations: NonZeroU32::MIN.saturating_add(2),
            max_duration_ms: None,
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: Vec::new(),
            exit_when: None,
        };
        let nodes = vec![
            input("spec", "v1"),
            agent("a", None),
            FlowNode {
                kind: NodeKind::LoopController { policy },
                ..input("l", "")
            },
            agent("b", Some("l")),
            agent("q", Some("l")),
            agent("w", None),
        ];
        let wires = [
            ("spec", "out", "a"),
            ("a", "out", "l"),
            ("l", ports::LOOP_CONTINUE, "b"),
            ("b", "out", "q"),
            ("l", ports::LOOP_EXIT, "w"),
        ];
        let mut slice = graph(nodes, &wires);
        slice.edges.push(FlowEdge {
            kind: EdgeKind::LoopBack,
            ..edge("q", "out", "l")
        });
        let mut ended = row(
            "l",
            2,
            &map(&[("a", text("a1"))]),
            map(&[(ports::LOOP_EXIT, text("q2"))]),
        );
        ended.node.break_reason = Some(BreakReason::MaxIterationsReached);
        let inside = |id: &str, i: u32| row(id, i, &Outputs::new(), out(&format!("{id}{i}")));
        let rows = vec![
            row("a", 1, &map(&[("spec", text("v1"))]), out("a1")),
            ended.clone(),
            inside("b", 2),
            inside("b", 1),
            inside("q", 2),
            inside("q", 1),
            row("w", 1, &map(&[("l", text("q2"))]), out("w1")),
        ];
        assert_eq!(
            taken(&slice, &rows, false),
            ["a", "b", "l", "q", "spec", "w"]
        );
        let plan = plan_reuse(&slice, &scope(), &WORDS, &rows, false);
        assert_eq!(
            plan.get(&NodeId::from("q")).map(|s| &s.outputs),
            Some(&out("q2"))
        );
        assert_eq!(taken(&slice, &rows, true), ["a", "b", "l", "q", "spec"]);

        let no_q: Vec<_> = rows
            .iter()
            .filter(|r| r.node.node_id.as_str() != "q")
            .cloned()
            .collect();
        let mut not_ended = rows.clone();
        not_ended[1].node.break_reason = None;
        let mut ran_twice = rows.clone();
        ran_twice.insert(0, inside("b", 1));
        let mut handed_else = rows.clone();
        handed_else[1].handoff_hash = handoff_hash(&map(&[("a", text("a0"))]), &WORDS);
        for broken in [no_q, not_ended, ran_twice, handed_else] {
            assert_eq!(taken(&slice, &broken, false), ["a", "spec"]);
        }
    }

    #[test]
    fn a_long_text_becomes_a_file_counted_in_characters_with_a_safe_name() {
        let port = PortId::from("prompt");
        let at_limit = "é".repeat(HANDOFF_INLINE_MAX_CHARS);
        let inline = prepare_handoff_payload(&port, &at_limit);
        assert_eq!(inline, HandoffPayload::Inline(at_limit.clone()));
        let over = format!("{at_limit}é");
        let file = HandoffPayload::File {
            file_name: "prompt.md".to_owned(),
            text: over.clone(),
        };
        assert_eq!(prepare_handoff_payload(&port, &over), file);

        let name = |id: &str| match prepare_handoff_payload(&PortId::from(id), &over) {
            HandoffPayload::File { file_name, .. } => file_name,
            HandoffPayload::Inline(_) => String::new(),
        };
        let long = "x".repeat(300);
        for id in [
            "../../etc/passwd",
            "a\\b",
            "-rf",
            ".env",
            "con",
            "COM1.txt",
            "a\u{0}\nb",
            "",
            &long,
        ] {
            let stem = name(id)
                .strip_suffix(".md")
                .map(str::to_owned)
                .unwrap_or_default();
            let plain = stem.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            assert!(
                stem.starts_with('_') && plain && stem.len() <= 60,
                "{id:?} -> {stem}"
            );
        }
        assert_ne!(name("a/b"), name("a\\b"));
        assert_eq!(name("out-2.v1"), "out-2.v1.md");
    }
}
