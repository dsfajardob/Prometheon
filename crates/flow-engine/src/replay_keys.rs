//! Replay safety: which recorded work a retried attempt of a session's unit takes again, and
//! when a text is too long for a brief. Pure (HC7): the daemon reads the rows and writes the
//! files. Reuse of a finished loop is a later row: a loop and everything after it run again.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use flow_contracts::{
    Blake3Hash, EdgeKind, FlowEdge, FlowGraph, FlowNode, FlowValue, HarnessCommandLine,
    NodeExecutionSnapshot, NodeId, NodeKind, NodeRunStatus, PortId, QuotaStatus, RunKey,
    RunKeyScope, ScratchFile, TokenUsage, ports,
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
/// words its work was asked with. `asked_with` is positional and of any length: the caller passes
/// the same positions when a row is recorded and when a plan is made, an absent word as `""`.
/// It hashes bytes built here, never a serializer's: ports sorted, each value as its JSON tree
/// with object keys sorted, an integer by its digits, a float by its IEEE-754 bits (`1` and
/// `1.0` differ, as in the stored JSON), every text and list tagged and length-prefixed (so
/// `("ab", "c")` and `("a", "bc")` differ, and so do a value and a word).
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
            for item in items {
                put_json(h, item);
            }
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

/// The newest succeeded row (`recorded` is newest first) of `key`'s text, when it was handed
/// what hashes to `handoff`: an older row is never taken, though its hash is equal (a repair or a
/// changed value came between). None for a `disabled` node. Nothing of the agent is in the key or
/// the hash: an edited agent still takes its row.
#[must_use]
pub fn lookup_reusable_output<'a>(
    recorded: &'a [RecordedOutput],
    key: &RunKey,
    handoff: &Blake3Hash,
    disabled: bool,
) -> Option<&'a RecordedOutput> {
    let text = key.to_string();
    let mut rows = recorded
        .iter()
        .filter(|r| r.run_key == text && r.node.node_id == key.node_id);
    let newest = rows.find(|r| r.node.status == NodeRunStatus::Succeeded);
    newest.filter(|r| r.handoff_hash == *handoff && !disabled)
}

/// The nodes of `slice` a retry of `scope`'s work takes from `recorded` (newest first) instead
/// of running: the snapshots to seed (`RunCheckpoint::completed`). Call it only when the earlier
/// attempt failed without being cut; a cut run resumes from the daemon's `run_checkpoint`.
///
/// An agent, code or harness node is taken when it is on, every node feeding it is taken, no
/// connection into it has a condition, at most one workspace reaches each of its `workspace` and
/// `feedback` ports, and [`lookup_reusable_output`] finds a row for its key (iteration 1) and
/// the hash of what it would be handed now (`asked_with` as in [`handoff_hash`]). Never taken,
/// nor anything after them: the step's last nodes (read by no other node: the attempt failed,
/// so what they recorded was refused), a loop and the nodes inside it, a router, a flow step
/// (its child session is found by its own key, never from `node_runs`). `Start` and
/// `Input` nodes are taken as their executors leave them, so a taken node they feed is not
/// started again; nothing is returned when no recorded node is taken.
#[must_use]
pub fn plan_reuse(
    slice: &FlowGraph,
    scope: &RunKeyScope,
    asked_with: &[&str],
    recorded: &[RecordedOutput],
) -> BTreeMap<NodeId, NodeExecutionSnapshot> {
    let mut nodes: BTreeMap<_, _> = slice.nodes.iter().map(|n| (&n.id, n)).collect();
    nodes.retain(|_, n| !is_visual_only_kind(&n.kind));
    let inside =
        |e: &&FlowEdge| nodes.contains_key(&e.source_node) && nodes.contains_key(&e.target_node);
    let edges: Vec<_> = slice.edges.iter().filter(inside).collect();
    let read: BTreeSet<_> = edges
        .iter()
        .filter(|e| e.source_node != e.target_node)
        .map(|e| &e.source_node)
        .collect();
    let bodies = loop_body_nodes_map(slice);
    let looped = bodies.keys().chain(bodies.values().flatten());
    let resolved = looped.map(|id| (id.clone(), None)).collect();
    let mut walk = Walk {
        edges,
        scope,
        asked_with,
        recorded,
        resolved,
    };
    let (mut taken, mut any_recorded, mut progressed) = (BTreeMap::new(), false, true);
    while progressed {
        progressed = false;
        for (id, node) in &nodes {
            let feeds = |e: &&&FlowEdge| e.target_node == **id && e.source_node != **id;
            // For each feeder: `None` while undecided, `Some(None)` when it is not taken.
            let states: Vec<_> = walk
                .edges
                .iter()
                .filter(feeds)
                .map(|e| walk.resolved.get(&e.source_node))
                .collect();
            if walk.resolved.contains_key(*id) || states.contains(&None) {
                continue;
            }
            progressed = true;
            let fed = !states.contains(&Some(&None));
            let outcome = walk.take(node, !read.contains(*id)).filter(|_| fed);
            any_recorded |= outcome
                .as_ref()
                .is_some_and(|(_, recorded_work)| *recorded_work);
            let outputs = outcome.as_ref().map(|(snap, _)| snap.outputs.clone());
            walk.resolved.insert((*id).clone(), outputs);
            taken.extend(outcome.map(|(snap, _)| ((*id).clone(), snap)));
        }
    }
    if any_recorded { taken } else { BTreeMap::new() }
}

type Outputs = BTreeMap<PortId, FlowValue>;

struct Walk<'a> {
    edges: Vec<&'a FlowEdge>,
    scope: &'a RunKeyScope,
    asked_with: &'a [&'a str],
    recorded: &'a [RecordedOutput],
    /// The outputs of each node decided so far; `None` for a node that is not taken.
    resolved: BTreeMap<NodeId, Option<Outputs>>,
}

impl Walk<'_> {
    /// The snapshot of a node whose feeders are all taken, and whether it is recorded work.
    fn take(&self, node: &FlowNode, last: bool) -> Option<(NodeExecutionSnapshot, bool)> {
        if is_disabled(node) {
            return None;
        }
        let (port, value) = match &node.kind {
            NodeKind::Start {} => (ports::START_OUT, FlowValue::Text("start".to_owned())),
            NodeKind::Input { value } => (ports::INPUT_OUT, value.clone()),
            NodeKind::Agent { .. } | NodeKind::Code { .. } | NodeKind::Harness { .. } if !last => {
                let hash = handoff_hash(&self.handed(&node.id)?, self.asked_with);
                let key = self.scope.node_key(&node.id, 1);
                let row = lookup_reusable_output(self.recorded, &key, &hash, false)?;
                return Some((row.node.clone(), true));
            }
            NodeKind::Agent { .. }
            | NodeKind::Code { .. }
            | NodeKind::Harness { .. }
            | NodeKind::End {}
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. } => return None,
        };
        Some((source_snapshot(node, port, &value), false))
    }

    /// What `node` would be handed now, gathered as `FlowCoordinator::collect_forward_inputs`
    /// does; `None` when a feeder is not taken, a connection into it has a condition, or a second
    /// workspace reaches it on `workspace` or `feedback` (that one goes only to the node's
    /// `workspace_inputs`, which no hash sees).
    fn handed(&self, node: &NodeId) -> Option<Outputs> {
        let (mut inputs, mut workspaces) = (Outputs::new(), BTreeSet::new());
        let into = |e: &&&FlowEdge| e.target_node == *node && e.kind == EdgeKind::Forward;
        for edge in self.edges.iter().filter(into) {
            let when = edge.when.as_deref().is_some_and(|w| !w.trim().is_empty());
            if when || edge.is_default == Some(true) {
                return None;
            }
            let outputs = self.resolved.get(&edge.source_node)?.as_ref()?;
            let value = outputs
                .get(&edge.source_port)
                .cloned()
                .unwrap_or(FlowValue::Skip);
            let port = edge.target_port.as_str();
            let workspace = matches!(value, FlowValue::Workspace(_));
            let merged = matches!(
                port,
                ports::HARNESS_IN_WORKSPACE | ports::HARNESS_IN_FEEDBACK
            );
            if workspace && merged && !workspaces.insert(port) {
                return None;
            }
            // A skip never covers what a port holds; the workspace port keeps its first value.
            let first = workspace && port == ports::HARNESS_IN_WORKSPACE;
            let keep = |held: &FlowValue| value.is_skip() || (first && !held.is_skip());
            if !inputs.get(&edge.target_port).is_some_and(keep) {
                inputs.insert(edge.target_port.clone(), value);
            }
        }
        Some(inputs)
    }
}

/// A `Start` or `Input` node as its executor leaves it (`StartExecutor`, `InputExecutor`).
fn source_snapshot(node: &FlowNode, port: &str, value: &FlowValue) -> NodeExecutionSnapshot {
    NodeExecutionSnapshot {
        node_id: node.id.clone(),
        status: NodeRunStatus::Succeeded,
        iteration: 1,
        token_usage: TokenUsage::default(),
        quota_status: QuotaStatus::default(),
        break_reason: None,
        outputs: build_broadcast_outputs(node, PortId::from(port), value),
        log_asset: None,
        error: None,
        composed_prompt: None,
    }
}

/// A text of at most [`HANDOFF_INLINE_MAX_CHARS`] characters stays inline; a longer one becomes
/// the file `<port>.md` with the whole text, a port id that is not a safe file name renamed by
/// `input_name`.
#[must_use]
pub fn prepare_handoff_payload(port: &PortId, text: &str) -> HandoffPayload {
    if text.chars().nth(HANDOFF_INLINE_MAX_CHARS).is_none() {
        return HandoffPayload::Inline(text.to_owned());
    }
    let (file_name, text) = (format!("{}.md", input_name(port)), text.to_owned());
    HandoffPayload::File { file_name, text }
}

/// The file in the run's scratch folder that holds a prompt too long for a command line.
pub const LONG_PROMPT_FILE: &str = "task-prompt.md";

/// A prompt a CLI takes as its operand after `--` (with nothing on stdin, so its checked help
/// confirms no stdin input) that is longer than [`HANDOFF_INLINE_MAX_CHARS`] characters is
/// written whole to [`LONG_PROMPT_FILE`] in the run's scratch folder `scratch_dir`, and the
/// operand becomes one short line naming that file. Pure: the runner writes the scratch files
/// before the CLI starts.
pub fn hand_long_prompt_as_file(cmd: &mut HarnessCommandLine, scratch_dir: &Path) {
    let operand = cmd
        .args
        .len()
        .checked_sub(2)
        .filter(|_| cmd.stdin.is_none());
    if operand
        .and_then(|i| cmd.args.get(i))
        .is_none_or(|a| a != "--")
    {
        return;
    }
    let Some(prompt) = cmd.args.last_mut() else {
        return;
    };
    let chars = prompt.chars().count();
    if chars <= HANDOFF_INLINE_MAX_CHARS {
        return;
    }
    let path = scratch_dir.join(LONG_PROMPT_FILE);
    let note = format!(
        "Your task is long ({chars} characters); do what it says. Read it from the file {}",
        path.display()
    );
    let contents = std::mem::replace(prompt, note);
    cmd.scratch_files.push(ScratchFile {
        relative_path: LONG_PROMPT_FILE.to_owned(),
        contents,
    });
}

/// A long text handed to an agent as a file: its port, the file and the whole text it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandedFile {
    pub port: PortId,
    pub path: PathBuf,
    pub text: String,
}

/// The inputs as an agent's brief shows them, and the files to write before it starts. Each
/// text [`prepare_handoff_payload`] calls long is replaced by a note naming its file
/// `<scratch_dir>/.flow-inputs/<name>/<name>.md`, the folder where an asset input is put too;
/// every other value stays. The path ends the note with no stop, so no `.` is taken as part of
/// it. Pure: the executor writes the files, a held breakpoint only shows the note. Two ports
/// whose folders would be one (also when they differ only in case) are refused, with the port
/// named and never the text.
pub fn hand_long_texts_as_files(
    inputs: &Outputs,
    scratch_dir: &Path,
) -> Result<(Outputs, Vec<HandedFile>), String> {
    let (mut shown, mut files, mut folders) = (inputs.clone(), Vec::new(), BTreeSet::new());
    for (port, value) in &mut shown {
        let long = match value {
            FlowValue::Text(text) => match prepare_handoff_payload(port, text) {
                HandoffPayload::File { file_name, text } => Some((file_name, text)),
                HandoffPayload::Inline(_) => continue,
            },
            FlowValue::Asset(_) => None,
            FlowValue::Json(_) | FlowValue::Workspace(_) | FlowValue::Skip => continue,
        };
        let folder = input_folder(scratch_dir, port);
        if !folders.insert(folder.to_string_lossy().to_lowercase()) {
            return Err(format!(
                "the input port '{port}' has the folder {} of another port",
                folder.display()
            ));
        }
        if let Some((file_name, text)) = long {
            let path = folder.join(file_name);
            let n = text.chars().count();
            let note = format!(
                "This value is long ({n} characters). Read it from the file {}",
                path.display()
            );
            *value = FlowValue::Text(note);
            files.push(HandedFile {
                port: port.clone(),
                path,
                text,
            });
        }
    }
    Ok((shown, files))
}

/// `.flow-inputs` in a node's run scratch folder, where the files it is handed are put.
#[must_use]
pub fn inputs_dir(scratch_dir: &Path) -> PathBuf {
    scratch_dir.join(".flow-inputs")
}

/// The folder of a port's input files: `.flow-inputs/<input_name>`.
pub(crate) fn input_folder(scratch_dir: &Path, port: &PortId) -> PathBuf {
    inputs_dir(scratch_dir).join(input_name(port))
}

/// A port's name as a folder or a file name. A port id that is not a safe file name (empty, over
/// 64 characters, a character but a lowercase ASCII letter, digit, `_`, `-` or `.`, a first one
/// but a letter or digit, a `..`, a last `.`, a name Windows reserves such as `con`) becomes
/// `_<its first 48 characters, all but letters and digits as _>_<8 hex of its BLAKE3 hash>`: no
/// path separator, `..`, leading `-` or control character reaches the name, ids that differ only
/// in case never share a file, and it never equals a safe id's name.
fn input_name(port: &PortId) -> String {
    let id = port.as_str();
    let stem = id.split('.').next().unwrap_or(id).to_ascii_uppercase();
    let digit = |c: char| c.is_ascii_digit();
    let device = |p: &str| stem.len() == 4 && stem.starts_with(p) && stem.ends_with(digit);
    let reserved =
        ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) || device("COM") || device("LPT");
    let first = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    let plain = |c: char| first(c) || matches!(c, '_' | '-' | '.');
    let dots = id.contains("..") || id.ends_with('.');
    let safe = id.len() <= 64 && id.starts_with(first) && id.chars().all(plain) && !dots;
    if safe && !reserved {
        id.to_owned()
    } else {
        let underscore = |c: char| if c.is_ascii_alphanumeric() { c } else { '_' };
        let kept: String = id.chars().take(48).map(underscore).collect();
        let hash = blake3::hash(id.as_bytes()).to_hex();
        format!("_{kept}_{}", hash.get(..8).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::{
        AgentId, AssetHandle, AssetKind, BreakReason, FlowId, FlowNodeUiMeta, GitSnapshot,
        LoopPolicy, NodeExecutionRequest, NodeExecutor, NodePosition, RunId, SessionId, TurnId,
        WorkspacePaths,
    };
    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::executors::{InputExecutor, StartExecutor};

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

    fn workspace(sha: &str) -> FlowValue {
        FlowValue::Workspace(GitSnapshot {
            repo_root: PathBuf::from("/repo"),
            commit_sha: sha.to_owned(),
            hidden_ref: format!("refs/flows/run_1/{sha}"),
            diff_asset: None,
            folder_heads: None,
        })
    }

    fn map(pairs: &[(&str, FlowValue)]) -> Outputs {
        (pairs.iter())
            .map(|(p, v)| (PortId::from(*p), v.clone()))
            .collect()
    }

    fn out(v: &str) -> Outputs {
        map(&[("out", text(v))])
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

    fn node(id: &str, kind: NodeKind) -> FlowNode {
        FlowNode {
            kind,
            ..input(id, "")
        }
    }

    fn agent(id: &str) -> FlowNode {
        let kind = NodeKind::Agent {
            agent_id: Some(AgentId::new(format!("agt_{id}"))),
            overrides: None,
            output_globs: Vec::new(),
            required_output: None,
        };
        node(id, kind)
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

    /// The succeeded row of `node` at iteration 1 under [`scope`], handed `handed`.
    fn row(node: &str, handed: &Outputs, outputs: Outputs) -> RecordedOutput {
        RecordedOutput {
            run_key: scope().node_key(&NodeId::from(node), 1).to_string(),
            handoff_hash: handoff_hash(handed, &WORDS),
            node: NodeExecutionSnapshot {
                node_id: NodeId::from(node),
                status: NodeRunStatus::Succeeded,
                iteration: 1,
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

    fn taken(slice: &FlowGraph, rows: &[RecordedOutput]) -> Vec<String> {
        let plan = plan_reuse(slice, &scope(), &WORDS, rows);
        plan.into_keys().map(|id| id.0).collect()
    }

    /// `spec` → `a` → `b` → `c` → `d`, with the rows of a first try that was handed `v1`.
    fn chain(spec: &str) -> (FlowGraph, Vec<RecordedOutput>) {
        let nodes = vec![
            input("spec", spec),
            agent("a"),
            agent("b"),
            agent("c"),
            agent("d"),
        ];
        let wires = [
            ("spec", "out", "a"),
            ("a", "out", "b"),
            ("b", "out", "c"),
            ("c", "out", "d"),
        ];
        let rows = vec![
            row("a", &map(&[("spec", text("v1"))]), out("a1")),
            row("b", &map(&[("a", text("a1"))]), out("b1")),
            row("c", &map(&[("b", text("b1"))]), out("c1")),
            row("d", &map(&[("c", text("c1"))]), out("d1")),
        ];
        (graph(nodes, &wires), rows)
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
        // Pinned: a change of a tag or of the serde shape of a value shows here.
        let asset = FlowValue::Asset(AssetHandle {
            hash: Blake3Hash::from("ab12"),
            kind: AssetKind::Image,
            mime: "image/png".to_owned(),
            size_bytes: 7,
            filename: "a.png".to_owned(),
            producer_node: NodeId::from("a"),
        });
        let pinned = map(&[("w", workspace("c0ffee")), ("x", asset)]);
        let pin = "efd694df3be89c27ce97b17d94372f1d616f802c5697f34bbbcf935d26b5e0be";
        assert_eq!(hash(&pinned, &["fix", ""]).0, pin);
    }

    #[test]
    fn only_the_newest_succeeded_row_of_a_key_is_found_and_never_for_a_disabled_node() {
        let (v1, v2) = (map(&[("spec", text("v1"))]), map(&[("spec", text("v2"))]));
        let (key, hash) = (
            scope().node_key(&NodeId::from("a"), 1),
            handoff_hash(&v1, &WORDS),
        );
        let find = |rows: &[RecordedOutput]| {
            let found = lookup_reusable_output(rows, &key, &hash, false);
            found.map(|r| r.node.outputs.clone())
        };
        let rows = [row("a", &v1, out("newer")), row("a", &v1, out("older"))];
        assert_eq!(find(&rows), Some(out("newer")));
        assert_eq!(lookup_reusable_output(&rows, &key, &hash, true), None);
        let other = RunKeyScope {
            revision: NonZeroU32::MAX,
            ..scope()
        };
        let other_key = other.node_key(&NodeId::from("a"), 1);
        assert_eq!(
            lookup_reusable_output(&rows, &other_key, &hash, false),
            None
        );
        // A repair came between: the older row has the hash, the newest does not.
        assert_eq!(
            find(&[row("a", &v2, out("repaired")), row("a", &v1, out("a1"))]),
            None
        );
        for status in [NodeRunStatus::Failed, NodeRunStatus::Cancelled] {
            let mut refused = row("a", &v1, out("a1"));
            refused.node.status = status;
            assert_eq!(find(&[refused.clone()]), None, "{status:?}");
            // The newest succeeded row is the one before it.
            assert_eq!(find(&[refused, row("a", &v1, out("a0"))]), Some(out("a0")));
        }
    }

    #[test]
    fn recorded_work_is_taken_also_after_its_agent_was_edited_but_not_after_a_change() {
        let (mut slice, rows) = chain("v1");
        assert_eq!(taken(&slice, &rows), ["a", "b", "c", "spec"]);
        let plan = plan_reuse(&slice, &scope(), &WORDS, &rows);
        assert_eq!(
            plan.get(&NodeId::from("b")).map(|s| &s.outputs),
            Some(&out("b1"))
        );
        let spec = plan.get(&NodeId::from("spec")).map(|s| &s.outputs);
        assert_eq!(spec, Some(&map(&[("out", text("v1"))])));
        let edited = NodeKind::Agent {
            agent_id: Some(AgentId::new("agt_other")),
            overrides: None,
            output_globs: vec!["*.md".to_owned()],
            required_output: None,
        };
        slice.nodes[1] = FlowNode {
            kind: edited,
            label: "edited".to_owned(),
            ..agent("a")
        };
        assert_eq!(taken(&slice, &rows), ["a", "b", "c", "spec"]);

        let (changed_entry, rows) = chain("v2");
        assert!(taken(&changed_entry, &rows).is_empty());
        assert!(plan_reuse(&slice, &scope(), &["fix the tests", ""], &rows).is_empty());
        let mut b_was_handed_else = rows.clone();
        b_was_handed_else[1] = row("b", &map(&[("a", text("a0"))]), out("b1"));
        assert_eq!(taken(&slice, &b_was_handed_else), ["a", "spec"]);
        let mut a_failed = rows;
        a_failed[0].node.status = NodeRunStatus::Failed;
        assert!(taken(&slice, &a_failed).is_empty());
    }

    #[test]
    fn a_disabled_node_a_router_a_flow_step_or_a_condition_takes_nothing_from_there_on() {
        let (mut slice, rows) = chain("v1");
        slice.nodes[2].ui_meta = Some(FlowNodeUiMeta {
            enabled: Some(false),
            ..FlowNodeUiMeta::default()
        });
        assert_eq!(taken(&slice, &rows), ["a", "spec"]);

        let (mut slice, rows) = chain("v1");
        let router = NodeKind::Router {
            route_field: None,
            routes: Vec::new(),
        };
        slice.nodes[2] = node("b", router);
        assert_eq!(taken(&slice, &rows), ["a", "spec"]);

        // A flow step is never taken from `node_runs`, though `b`'s row is there.
        let (mut slice, rows) = chain("v1");
        let sub = NodeKind::SubFlow {
            flow_id: FlowId::from("flw_child"),
            pinned_version: None,
            output_kind: flow_contracts::OutputKind::Text,
            input_template: None,
            given_bindings: None,
            folder_access: None,
            yolo: None,
            limits: None,
            skip_spec_if_card_is_spec: None,
        };
        slice.nodes[2] = node("b", sub);
        assert_eq!(taken(&slice, &rows), ["a", "spec"]);

        for (when, is_default) in [(Some("x".to_owned()), None), (None, Some(true))] {
            let (mut slice, rows) = chain("v1");
            slice.edges[0] = FlowEdge {
                when,
                is_default,
                ..edge("spec", "out", "a")
            };
            assert!(taken(&slice, &rows).is_empty());
        }
    }

    #[test]
    fn the_last_nodes_of_the_step_run_again_and_the_ones_before_them_do_not() {
        let nodes = vec![input("spec", "v1"), agent("a"), agent("l1"), agent("l2")];
        let fork = graph(
            nodes,
            &[("spec", "out", "a"), ("a", "out", "l1"), ("a", "out", "l2")],
        );
        let a_out = map(&[("a", text("a1"))]);
        let (_, chain_rows) = chain("v1");
        let rows = [
            chain_rows[0].clone(),
            row("l1", &a_out, out("x")),
            row("l2", &a_out, out("y")),
        ];
        assert_eq!(taken(&fork, &rows), ["a", "spec"]);
    }

    #[test]
    fn a_diamond_takes_its_unchanged_branch_and_not_the_join() {
        let diamond = |y: &str| {
            let nodes = vec![
                input("in1", "x"),
                input("in2", y),
                agent("b1"),
                agent("b2"),
                agent("j"),
                agent("k"),
            ];
            let wires = [
                ("in1", "out", "b1"),
                ("in2", "out", "b2"),
                ("b1", "out", "j"),
                ("b2", "out", "j"),
                ("j", "out", "k"),
            ];
            graph(nodes, &wires)
        };
        let rows = [
            row("b1", &map(&[("in1", text("x"))]), out("b1")),
            row("b2", &map(&[("in2", text("y1"))]), out("b2")),
            row(
                "j",
                &map(&[("b1", text("b1")), ("b2", text("b2"))]),
                out("j"),
            ),
        ];
        assert_eq!(
            taken(&diamond("y1"), &rows),
            ["b1", "b2", "in1", "in2", "j"]
        );
        assert_eq!(taken(&diamond("y2"), &rows), ["b1", "in1", "in2"]);
    }

    #[test]
    fn a_join_of_two_workspaces_is_not_taken_nor_anything_after_it() {
        for port in [ports::HARNESS_IN_WORKSPACE, ports::HARNESS_IN_FEEDBACK] {
            let nodes = vec![
                input("in1", "x"),
                input("in2", "y"),
                agent("b1"),
                agent("b2"),
                agent("j"),
                agent("c"),
                agent("d"),
            ];
            let wires = [
                ("in1", "out", "b1"),
                ("in2", "out", "b2"),
                ("j", "out", "c"),
                ("c", "out", "d"),
            ];
            let mut slice = graph(nodes, &wires);
            for branch in ["b1", "b2"] {
                let to_port = FlowEdge {
                    target_port: PortId::from(port),
                    ..edge(branch, "ws", "j")
                };
                slice.edges.push(to_port);
            }
            let first = if port == ports::HARNESS_IN_WORKSPACE {
                "ws1"
            } else {
                "ws2"
            };
            let rows = [
                row(
                    "b1",
                    &map(&[("in1", text("x"))]),
                    map(&[("ws", workspace("ws1"))]),
                ),
                row(
                    "b2",
                    &map(&[("in2", text("y"))]),
                    map(&[("ws", workspace("ws2"))]),
                ),
                row("j", &map(&[(port, workspace(first))]), out("j1")),
                row("c", &map(&[("j", text("j1"))]), out("c1")),
            ];
            assert_eq!(taken(&slice, &rows), ["b1", "b2", "in1", "in2"], "{port}");
        }
    }

    #[test]
    fn no_loop_is_taken_nor_anything_after_it() {
        let policy = LoopPolicy {
            max_iterations: NonZeroU32::MIN.saturating_add(2),
            max_duration_ms: None,
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: Vec::new(),
            exit_when: None,
        };
        let inside = |id: &str| FlowNode {
            ui_meta: Some(FlowNodeUiMeta {
                parent_loop_id: Some(NodeId::from("l")),
                ..FlowNodeUiMeta::default()
            }),
            ..agent(id)
        };
        let nodes = vec![
            input("spec", "v1"),
            agent("a"),
            node("l", NodeKind::LoopController { policy }),
            inside("b"),
            // Inside the loop though nothing of the loop feeds it.
            inside("b2"),
            agent("w"),
            agent("z"),
        ];
        let wires = [
            ("spec", "out", "a"),
            ("a", "out", "l"),
            ("l", ports::LOOP_CONTINUE, "b"),
            ("a", "out", "b2"),
            ("b2", "out", "b"),
            ("l", ports::LOOP_EXIT, "w"),
            ("w", "out", "z"),
        ];
        let mut slice = graph(nodes, &wires);
        slice.edges.push(FlowEdge {
            kind: EdgeKind::LoopBack,
            ..edge("b", "out", "l")
        });
        let mut ended = row(
            "l",
            &map(&[("a", text("a1"))]),
            map(&[(ports::LOOP_EXIT, text("b1"))]),
        );
        ended.node.break_reason = Some(BreakReason::MaxIterationsReached);
        let rows = [
            row("a", &map(&[("spec", text("v1"))]), out("a1")),
            ended,
            row("b", &map(&[("l", text("a1"))]), out("b1")),
            row("b2", &map(&[("a", text("a1"))]), out("b21")),
            row("w", &map(&[("l", text("b1"))]), out("w1")),
            row("z", &map(&[("w", text("w1"))]), out("z1")),
        ];
        assert_eq!(taken(&slice, &rows), ["a", "spec"]);
    }

    #[tokio::test]
    async fn start_and_input_are_taken_as_their_executors_leave_them() {
        let start = node("s", NodeKind::Start {});
        let cases: [(FlowNode, &dyn NodeExecutor); 2] =
            [(start, &StartExecutor), (input("i", "v"), &InputExecutor)];
        for (node, executor) in cases {
            let (run, paths, cancel) = (
                RunId::from("run_1"),
                WorkspacePaths::of(Path::new("/w")),
                CancellationToken::new(),
            );
            let req = NodeExecutionRequest::new(
                run,
                paths,
                node.clone(),
                1,
                Outputs::new(),
                cancel,
                None,
            );
            let executed = executor
                .execute(req)
                .await
                .map(|r| r.outputs)
                .unwrap_or_default();
            // `x` was handed what the executor gives, so it is taken only if the plan gives it too.
            let value = executed.get(&PortId::from("out")).cloned();
            let handed = map(&[(node.id.as_str(), value.unwrap_or(FlowValue::Skip))]);
            let rows = [row("x", &handed, out("x1"))];
            let slice = graph(
                vec![node.clone(), agent("x"), agent("y")],
                &[(node.id.as_str(), "out", "x"), ("x", "out", "y")],
            );
            let plan = plan_reuse(&slice, &scope(), &WORDS, &rows);
            assert_eq!(
                plan.get(&node.id).map(|s| s.outputs.clone()),
                Some(executed),
                "{:?}",
                node.kind
            );
        }
    }

    #[test]
    fn a_text_handed_as_a_file_is_hashed_whole_so_a_retry_takes_its_node_again()
    -> Result<(), String> {
        let long = "x".repeat(HANDOFF_INLINE_MAX_CHARS + 1);
        let nodes = vec![input("spec", &long), agent("a"), agent("b")];
        let slice = graph(nodes, &[("spec", "out", "a"), ("a", "out", "b")]);
        let handed = map(&[("spec", text(&long))]);
        assert_eq!(
            taken(&slice, &[row("a", &handed, out("a1"))]),
            ["a", "spec"]
        );
        // The note names the file of one try's run: a hash over it would miss on every retry.
        let (shown, _) = hand_long_texts_as_files(&handed, Path::new("/ws/runs/run_1/scratch/a"))?;
        assert!(taken(&slice, &[row("a", &shown, out("a1"))]).is_empty());
        Ok(())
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
            "a.",
            "Spec",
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
        assert_ne!(name("Spec").to_lowercase(), name("spec").to_lowercase());
        assert_eq!(name("out-2.v1"), "out-2.v1.md");
    }
}
