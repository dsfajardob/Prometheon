//! The flow tree as one thing (TREE-01B): which flows use which, a flow exported with every flow
//! it runs, and such a bundle checked and planned for import.
//!
//! Pure functions over immutable data. [`compute_flow_use_counts`] reads the flow steps of every
//! flow and template, so no table keeps the uses. [`build_flow_tree_bundle`] and
//! [`plan_bundled_flow_import`] hold a bundle to the rules of its TypeScript twin
//! (`parseAndValidateFlowTreeBundleJson`, `packages/domain/src/definitionRegistry.ts`), in its
//! sentences: each flow once and before the flows that run it, the root last, at most
//! [`MAX_BUNDLE_FLOWS`] flows and [`MAX_CHILD_DEPTH`] levels of flows below any of them. A flow
//! from outside the bundle is allowed and counts as one level.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use flow_contracts::{
    BundledFlowImportEntry, BundledFlowRemap, ExportSecretWarning, FLOW_TREE_BUNDLE_SCHEMA_VERSION,
    FlowConfigFile, FlowConsumerRef, FlowEngineBackend as _, FlowId, FlowTreeBundle,
    FlowUseCountsEntry, MAX_BUNDLE_FLOWS, MAX_CHILD_DEPTH, generate_prefixed_ulid,
};
use serde_json::Value;

use crate::{
    TurnRoundFlowEngine,
    flow_portability::{
        collect_secret_pattern_hits, prepare_flow_export, quarantine_imported_flow,
    },
    validator::validate_authored_flow,
};

/// For each flow, the other known flows one step away from it, each once.
type Edges<'a> = BTreeMap<&'a FlowId, Vec<&'a FlowId>>;

/// The flows `edges` reach from `from` at any depth, nearest first, each once.
fn reach<'a>(
    from: &'a FlowId,
    edges: &Edges<'a>,
    flows: &BTreeMap<&'a FlowId, &'a FlowConfigFile>,
) -> Vec<FlowConsumerRef> {
    let next = |id: &'a FlowId| edges.get(id).into_iter().flatten().copied();
    let mut queue: VecDeque<(&FlowId, bool)> = next(from).map(|id| (id, true)).collect();
    let (mut seen, mut found) = (BTreeSet::from([from]), Vec::new());
    while let Some((id, direct)) = queue.pop_front() {
        let Some(flow) = flows.get(id).filter(|_| seen.insert(id)) else {
            continue;
        };
        let (name, is_template) = (flow.name.clone(), flow.is_template);
        found.push(FlowConsumerRef {
            flow_id: id.clone(),
            name,
            is_template,
            direct,
        });
        queue.extend(next(id).map(|id| (id, false)));
    }
    found
}

/// Per flow or template of `flows`, the flows it runs and those that run it, at any depth, from
/// the flow steps of the files alone (a disabled one still names its flow). A flow that names
/// none and is named by none has no row; a flow not in `flows` is no use.
#[must_use]
pub fn compute_flow_use_counts(flows: &[FlowConfigFile]) -> Vec<FlowUseCountsEntry> {
    let mut by_id = BTreeMap::new();
    for flow in flows {
        by_id.entry(&flow.flow_id).or_insert(flow);
    }
    let (mut down, mut up) = (Edges::new(), Edges::new());
    for (&id, flow) in &by_id {
        for step in flow.subflow_nodes.iter().flatten() {
            let Some((&child, _)) = by_id.get_key_value(&step.flow_id) else {
                continue;
            };
            let runs = down.entry(id).or_default();
            if child != id && !runs.contains(&child) {
                runs.push(child);
                up.entry(child).or_default().push(id);
            }
        }
    }
    (by_id.keys())
        .filter_map(|&id| {
            let (uses, used_by) = (reach(id, &down, &by_id), reach(id, &up, &by_id));
            (!uses.is_empty() || !used_by.is_empty()).then(|| FlowUseCountsEntry {
                flow_id: id.clone(),
                uses,
                used_by,
            })
        })
        .collect()
}

/// The bundle rules of each flow, read in the bundle's order as the TypeScript twin reads them.
struct Order<'a> {
    /// The id of every flow of the bundle.
    bundled: BTreeSet<&'a str>,
    /// The levels of flows each flow read so far runs below it.
    levels: BTreeMap<FlowId, u32>,
}

impl Order<'_> {
    fn place(&mut self, at: usize, flow: &FlowConfigFile, errors: &mut Vec<String>) {
        let id = &flow.flow_id;
        if self.levels.contains_key(id) {
            errors.push(format!(
                "flows[{at}]: flow \"{id}\" is in the bundle twice."
            ));
        }
        let mut level = 0;
        for step in flow.subflow_nodes.iter().flatten() {
            let below = self.levels.get(&step.flow_id).copied();
            if below.is_none() && self.bundled.contains(step.flow_id.as_str()) {
                let child = &step.flow_id;
                errors.push(format!(
                    "flows[{at}]: \"{id}\" runs \"{child}\", which must come before it."
                ));
            }
            level = level.max(below.unwrap_or(0).saturating_add(1));
        }
        if level > MAX_CHILD_DEPTH {
            errors.push(format!(
                "flows[{at}]: \"{id}\" nests {level} levels of flows; at most {MAX_CHILD_DEPTH} are allowed."
            ));
        }
        self.levels.insert(id.clone(), level);
    }
}

fn count_problem(count: usize) -> Option<String> {
    (count == 0 || count > MAX_BUNDLE_FLOWS)
        .then(|| format!("A flow bundle holds 1 to {MAX_BUNDLE_FLOWS} flows, got {count}."))
}

/// `flow` and the flows below it that `load` finds, each once and after the flows it runs.
fn collect<'a>(
    flow: &'a FlowConfigFile,
    load: &dyn Fn(&FlowId) -> Option<&'a FlowConfigFile>,
    path: &mut Vec<&'a FlowId>,
    out: &mut Vec<&'a FlowConfigFile>,
) -> Result<(), String> {
    path.push(&flow.flow_id);
    for step in flow.subflow_nodes.iter().flatten() {
        let id = &step.flow_id;
        if path.contains(&id) {
            return Err(format!(
                "\"{id}\" is run by a flow it runs: a flow cannot contain itself."
            ));
        }
        if out.iter().any(|done| &done.flow_id == id) {
            continue;
        }
        if let Some(child) = load(id).filter(|child| &child.flow_id == id) {
            collect(child, load, path, out)?;
        }
    }
    path.pop();
    out.push(flow);
    Ok(())
}

/// `root` with every flow its flow steps run, at any depth, each once: each before the flows
/// that run it, the root last, each as `prepare_flow_export` leaves it, and each warning's
/// location and message starting with its flow's id. A flow `load` does not find stays out, as
/// an import allows. Refused: a flow that runs itself, and a tree an import would refuse.
pub fn build_flow_tree_bundle<'a>(
    root: &'a FlowConfigFile,
    load: &dyn Fn(&FlowId) -> Option<&'a FlowConfigFile>,
) -> Result<FlowTreeBundle, Vec<String>> {
    let mut flows = Vec::new();
    collect(root, load, &mut Vec::new(), &mut flows).map_err(|why| vec![why])?;
    if let Some(why) = count_problem(flows.len()) {
        return Err(vec![why]);
    }
    let bundled = flows.iter().map(|f| f.flow_id.as_str()).collect();
    let (mut order, mut errors) = (
        Order {
            bundled,
            levels: BTreeMap::new(),
        },
        Vec::new(),
    );
    for (at, flow) in flows.iter().enumerate() {
        order.place(at, flow, &mut errors);
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let mut secret_warnings = Vec::new();
    let flows = (flows.into_iter())
        .map(|flow| {
            let (flow, warnings) = prepare_flow_export(flow);
            let id = &flow.flow_id;
            secret_warnings.extend(warnings.into_iter().map(|w| ExportSecretWarning {
                location: format!("{id}: {}", w.location),
                pattern_id: w.pattern_id,
                message: format!("{id}: {}", w.message),
            }));
            flow
        })
        .collect();
    Ok(FlowTreeBundle {
        schema_version: FLOW_TREE_BUNDLE_SCHEMA_VERSION,
        root_flow_id: root.flow_id.clone(),
        flows,
        secret_warnings,
    })
}

/// One flow of a bundle, ready to be written.
#[derive(Clone, Debug, PartialEq)]
pub struct PlannedBundledFlow {
    /// Quarantined, under the id and name it is written as, its flow steps running the flows of
    /// the bundle under theirs.
    pub config: FlowConfigFile,
    pub entry: BundledFlowImportEntry,
}

/// What a bundled import writes, every flow checked before any is written.
#[derive(Clone, Debug, PartialEq)]
pub struct BundledFlowImportPlan {
    /// The root's id as written.
    pub root_flow_id: FlowId,
    /// In the bundle's order, the root last.
    pub flows: Vec<PlannedBundledFlow>,
}

/// A value as JavaScript's `String()` writes it, for the twin's sentence.
fn js_string(value: Option<&Value>) -> String {
    value.map_or_else(
        || "undefined".to_owned(),
        |v| v.as_str().map_or_else(|| v.to_string(), str::to_owned),
    )
}

fn warnings_problem(value: Option<&Value>) -> Option<String> {
    let Some(items) = value?.as_array() else {
        return Some("Expected array for secret_warnings".to_owned());
    };
    for (idx, item) in items.iter().enumerate() {
        let Some(item) = item.as_object() else {
            return Some(format!("Expected object for secret_warnings[{idx}]"));
        };
        let fields = ["location", "pattern_id", "message"];
        if let Some(field) = (fields.iter()).find(|f| !item.get(**f).is_some_and(Value::is_string))
        {
            return Some(format!("Expected string for {field}"));
        }
    }
    None
}

/// One flow of a bundle read and checked as an imported flow file is.
fn parse_flow(raw: &Value) -> Result<FlowConfigFile, Vec<String>> {
    let config: FlowConfigFile = serde_json::from_value(raw.clone())
        .map_err(|err| vec![format!("Invalid FlowConfigFile schema: {err}")])?;
    let engine = TurnRoundFlowEngine.class_name();
    if config.engine_class != engine {
        let class = &config.engine_class;
        return Err(vec![format!(
            "Unsupported engine_class \"{class}\" (expected \"{engine}\")."
        )]);
    }
    let graph = (TurnRoundFlowEngine.compile_config_to_graph(&config))
        .map_err(|err| vec![err.to_string()])?;
    validate_authored_flow(&graph).map_err(|errs| {
        errs.iter()
            .map(|err| format!("{err:?}"))
            .collect::<Vec<_>>()
    })?;
    Ok(config)
}

/// `name`, else the first of "name 2", "name 3"… no flow has (case ignored); now taken.
fn free_name(name: &str, taken: &mut BTreeSet<String>) -> String {
    let (mut free, mut n) = (name.to_owned(), 1_u32);
    while !taken.insert(free.to_lowercase()) {
        n = n.saturating_add(1);
        free = format!("{name} {n}");
    }
    free
}

/// Checks `raw`, a `FlowTreeBundle` as it arrived, as its TypeScript twin does and in its
/// sentences (no credential anywhere, every flow a valid flow file), and plans its write: each
/// flow quarantined (`quarantine_imported_flow`: code not reviewed, no write switches); one whose
/// id is in `taken_ids` under a new `flw_<ulid>`, one whose name is in `taken_names` (case
/// ignored) under the first free "Name 2", "Name 3"…; the flow steps of the bundle that run a
/// flow with a new id run it under that id.
pub fn plan_bundled_flow_import(
    raw: &Value,
    taken_ids: &BTreeSet<FlowId>,
    taken_names: &BTreeSet<String>,
) -> Result<BundledFlowImportPlan, Vec<String>> {
    let hits = collect_secret_pattern_hits(&raw.to_string());
    if !hits.is_empty() {
        return Err(vec![format!(
            "Flow bundle must not contain credentials or API key patterns ({}).",
            hits.join(", ")
        )]);
    }
    let Some(bundle) = raw.as_object() else {
        return Err(vec!["A flow bundle must be a JSON object.".to_owned()]);
    };
    let mut errors = Vec::new();
    let version = bundle.get("schema_version");
    if version.and_then(Value::as_u64) != Some(u64::from(FLOW_TREE_BUNDLE_SCHEMA_VERSION)) {
        errors.push(format!(
            "Unsupported flow bundle schema_version {} (expected {FLOW_TREE_BUNDLE_SCHEMA_VERSION}).",
            js_string(version)
        ));
    }
    let root = bundle
        .get("root_flow_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    let raw_flows = (bundle.get("flows").and_then(Value::as_array)).map_or(&[][..], Vec::as_slice);
    errors.extend(count_problem(raw_flows.len()));
    errors.extend(warnings_problem(bundle.get("secret_warnings")));
    if !errors.is_empty() {
        return Err(errors);
    }

    let bundled = (raw_flows.iter())
        .map(|raw| raw.get("flow_id").and_then(Value::as_str).unwrap_or(""))
        .collect();
    let mut order = Order {
        bundled,
        levels: BTreeMap::new(),
    };
    let mut parsed = Vec::with_capacity(raw_flows.len());
    for (at, raw_flow) in raw_flows.iter().enumerate() {
        match parse_flow(raw_flow) {
            Ok(config) => {
                order.place(at, &config, &mut errors);
                parsed.push(config);
            }
            Err(whys) => errors.extend(whys.into_iter().map(|why| format!("flows[{at}]: {why}"))),
        }
    }
    if errors.is_empty() && parsed.last().map(|f| f.flow_id.as_str()) != Some(root) {
        errors.push(format!(
            "The root flow \"{root}\" must be the last flow of the bundle."
        ));
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    let mut names: BTreeSet<String> = taken_names.iter().map(|n| n.to_lowercase()).collect();
    let mut new_ids: BTreeMap<FlowId, FlowId> = BTreeMap::new();
    let mut flows = Vec::with_capacity(parsed.len());
    for config in &parsed {
        let (mut config, quarantine) = quarantine_imported_flow(config);
        let (from_flow_id, from_name) = (config.flow_id.clone(), config.name.clone());
        if taken_ids.contains(&from_flow_id) {
            config.flow_id = FlowId::new(generate_prefixed_ulid("flw"));
            new_ids.insert(from_flow_id.clone(), config.flow_id.clone());
        }
        config.name = free_name(&from_name, &mut names);
        for step in config.subflow_nodes.iter_mut().flatten() {
            if let Some(to) = new_ids.get(&step.flow_id) {
                step.flow_id.clone_from(to);
            }
        }
        let (flow_id, name) = (config.flow_id.clone(), config.name.clone());
        let remap = (flow_id != from_flow_id || name != from_name).then(|| BundledFlowRemap {
            from_flow_id,
            to_flow_id: flow_id.clone(),
            from_name,
            to_name: name.clone(),
        });
        let entry = BundledFlowImportEntry {
            flow_id,
            name,
            remap,
            quarantine,
        };
        flows.push(PlannedBundledFlow { config, entry });
    }
    let root_flow_id =
        (flows.last()).map_or_else(|| FlowId::new(root), |f| f.entry.flow_id.clone());
    Ok(BundledFlowImportPlan {
        root_flow_id,
        flows,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A flow as the cases of the TypeScript twin write it: one step that runs `children`.
    fn raw(id: &str, children: &[&str]) -> Value {
        let steps: Vec<Value> = (children.iter().enumerate())
            .map(|(i, child)| {
                json!({ "node_id": format!("step_{i}"), "label": child,
                "flow_id": child, "output_kind": "Any", "turn_id": "make",
                "position": { "x": 300, "y": 0 } })
            })
            .collect();
        json!({ "schema_version": 1, "flow_id": id, "name": id, "description": "",
            "is_template": false, "engine_class": "TurnRoundFlowEngine",
            "start_node": { "node_id": "start", "label": "Start", "position": { "x": 0, "y": 0 } },
            "end_node": { "node_id": "end", "label": "End", "position": { "x": 900, "y": 0 } },
            "rounds": [], "turns": [{ "id": "make", "order_index": 1, "title": "Make", "description": "" }],
            "agents": [], "connections": [], "inputs": [], "loops": [], "subflow_nodes": steps })
    }

    fn flow(id: &str, children: &[&str]) -> Result<FlowConfigFile, serde_json::Error> {
        serde_json::from_value(raw(id, children))
    }

    fn bundle(flows: Vec<Value>, root: &str) -> Value {
        json!({ "schema_version": 1, "root_flow_id": root, "flows": flows })
    }

    /// `f0` … `f<n-1>`, each running the one before it; `f0` runs `first`.
    fn chain(n: usize, first: &[&str]) -> Vec<Value> {
        let ids: Vec<String> = (0..n).map(|i| format!("f{i}")).collect();
        (ids.iter().enumerate())
            .map(|(i, id)| match i.checked_sub(1).and_then(|p| ids.get(p)) {
                Some(below) => raw(id, &[below.as_str()]),
                None => raw(id, first),
            })
            .collect()
    }

    fn secret() -> String {
        format!("token ghp_{}", "a1".repeat(10))
    }

    #[test]
    fn use_counts_name_every_flow_above_and_below_from_the_files_alone() -> TestResult {
        let mut flows = vec![
            flow("studio", &["art", "missing"])?,
            flow("art", &["ink"])?,
            flow("tpl", &["art"])?,
            flow("ink", &[])?,
            flow("lone", &[])?,
            flow("ring_a", &["ring_b"])?,
            flow("ring_b", &["ring_a"])?,
        ];
        if let Some(tpl) = flows.get_mut(2) {
            tpl.is_template = true;
        }
        let refs = |list: &[FlowConsumerRef]| -> Vec<(String, bool)> {
            (list.iter())
                .map(|r| (r.flow_id.to_string(), r.direct))
                .collect()
        };
        let rows = compute_flow_use_counts(&flows);
        let got: Vec<_> = (rows.iter())
            .map(|r| (r.flow_id.to_string(), refs(&r.uses), refs(&r.used_by)))
            .collect();
        let row = |id: &str, uses: &[(&str, bool)], used_by: &[(&str, bool)]| {
            let own =
                |list: &[(&str, bool)]| list.iter().map(|(i, d)| ((*i).to_owned(), *d)).collect();
            (id.to_owned(), own(uses), own(used_by))
        };
        let want = vec![
            row("art", &[("ink", true)], &[("studio", true), ("tpl", true)]),
            row(
                "ink",
                &[],
                &[("art", true), ("studio", false), ("tpl", false)],
            ),
            row("ring_a", &[("ring_b", true)], &[("ring_b", true)]),
            row("ring_b", &[("ring_a", true)], &[("ring_a", true)]),
            row("studio", &[("art", true), ("ink", false)], &[]),
            row("tpl", &[("art", true), ("ink", false)], &[]),
        ];
        assert_eq!(got, want);
        let tpl = rows.first().and_then(|art| art.used_by.get(1));
        assert_eq!(
            tpl.map(|r| (r.name.as_str(), r.is_template)),
            Some(("tpl", true))
        );
        Ok(())
    }

    #[test]
    fn a_bundle_holds_the_tree_bottom_up_and_an_import_takes_it_back() -> TestResult {
        let studio = flow("studio", &["art", "missing", "ink"])?;
        let mut flows = vec![
            flow("art", &["ink"])?,
            flow("ink", &[])?,
            flow("lone", &[])?,
        ];
        flows.extend(
            (0..32)
                .map(|i| flow(&format!("w{i}"), &[]))
                .collect::<Result<Vec<_>, _>>()?,
        );
        flows.extend([flow("a", &["b"])?, flow("b", &["a"])?]);
        let deep: Vec<FlowConfigFile> = (chain(5, &[]).into_iter())
            .map(serde_json::from_value)
            .collect::<Result<_, _>>()?;
        flows.extend(deep);
        if let Some(lone) = flows.get_mut(2) {
            lone.description = secret();
        }
        let load = |id: &FlowId| flows.iter().find(|f| &f.flow_id == id);

        let made = build_flow_tree_bundle(&studio, &load).map_err(|e| e.join(" "))?;
        let ids: Vec<&str> = made.flows.iter().map(|f| f.flow_id.as_str()).collect();
        assert_eq!(
            (ids, made.root_flow_id.as_str()),
            (vec!["ink", "art", "studio"], "studio")
        );
        let plan = plan_bundled_flow_import(
            &serde_json::to_value(&made)?,
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert_eq!(plan.map(|p| p.flows.len()), Ok(3));

        let lone = load(&FlowId::from("lone")).ok_or("lone")?;
        let warnings = build_flow_tree_bundle(lone, &load)
            .map_err(|e| e.join(" "))?
            .secret_warnings;
        let first = warnings.first().ok_or("a warning")?;
        assert_eq!(first.location, "lone: description");
        assert!(
            first
                .message
                .starts_with("lone: Possible credential pattern")
        );

        let wide = flow(
            "wide",
            &(0..32)
                .map(|i| format!("w{i}"))
                .collect::<Vec<_>>()
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
        )?;
        for (about, root, refused) in [
            (
                "a flow that runs itself",
                "a",
                "\"a\" is run by a flow it runs: a flow cannot contain itself.",
            ),
            (
                "more than 32 flows",
                "wide",
                "A flow bundle holds 1 to 32 flows, got 33.",
            ),
            (
                "more than three levels",
                "f4",
                "flows[4]: \"f4\" nests 4 levels of flows; at most 3 are allowed.",
            ),
        ] {
            let top = if root == "wide" {
                &wide
            } else {
                load(&FlowId::from(root)).ok_or(root)?
            };
            assert_eq!(
                build_flow_tree_bundle(top, &load),
                Err(vec![refused.to_owned()]),
                "{about}"
            );
        }
        Ok(())
    }

    #[test]
    fn an_import_refuses_a_bundle_as_its_typescript_twin_does() {
        let mut other = raw("art", &[]);
        other["engine_class"] = json!("Other");
        let mut leaky = raw("art", &[]);
        leaky["description"] = json!(secret());
        let mut warned = bundle(vec![raw("art", &[])], "art");
        warned["secret_warnings"] = json!([{ "location": 1 }]);
        let many = (0..33).map(|i| raw(&format!("f{i}"), &[])).collect();
        for (about, input, refused) in [
            (
                "another schema version",
                json!({ "schema_version": 2, "root_flow_id": "art", "flows": [raw("art", &[])] }),
                "Unsupported flow bundle schema_version 2 (expected 1).",
            ),
            (
                "not an object",
                json!([]),
                "A flow bundle must be a JSON object.",
            ),
            (
                "a credential",
                bundle(vec![leaky], "art"),
                "Flow bundle must not contain credentials or API key patterns (ghp_*).",
            ),
            ("a bad warning", warned, "Expected string for location"),
            (
                "a flow after the flow that runs it",
                bundle(vec![raw("studio", &["art"]), raw("art", &[])], "art"),
                "flows[0]: \"studio\" runs \"art\", which must come before it.",
            ),
            (
                "the root not last",
                bundle(vec![raw("art", &[]), raw("studio", &["art"])], "art"),
                "The root flow \"art\" must be the last flow of the bundle.",
            ),
            (
                "a flow twice",
                bundle(vec![raw("art", &[]), raw("art", &[])], "art"),
                "flows[1]: flow \"art\" is in the bundle twice.",
            ),
            (
                "more than 32 flows",
                bundle(many, "f32"),
                "A flow bundle holds 1 to 32 flows, got 33.",
            ),
            (
                "more than three levels",
                bundle(chain(5, &[]), "f4"),
                "flows[4]: \"f4\" nests 4 levels of flows; at most 3 are allowed.",
            ),
            (
                "a flow from outside counts one level",
                bundle(chain(4, &["outside"]), "f3"),
                "flows[3]: \"f3\" nests 4 levels of flows; at most 3 are allowed.",
            ),
            (
                "a flow its own check refuses",
                bundle(vec![other], "art"),
                "flows[0]: Unsupported engine_class \"Other\" (expected \"TurnRoundFlowEngine\").",
            ),
        ] {
            let got = plan_bundled_flow_import(&input, &BTreeSet::new(), &BTreeSet::new());
            assert_eq!(got.map(|_| ()), Err(vec![refused.to_owned()]), "{about}");
        }
    }

    #[test]
    fn an_import_quarantines_every_flow_and_moves_taken_ids_and_names() -> TestResult {
        let mut art = raw("art", &["outside"]);
        art["name"] = json!("Art");
        art["agents"] = json!([{ "node_id": "writer", "label": "Writer", "agent_id": "agt_writer",
            "turn_id": "make", "position": { "x": 100, "y": 0 },
            "overrides": { "plugins": { "notes": { "switches": { "save_notes": true } } } } }]);
        art["code_nodes"] = json!([{ "node_id": "shape", "label": "Shape", "language": "Shell",
            "script": "echo hi", "output_kind": "Text", "reviewed": true, "turn_id": "make",
            "position": { "x": 200, "y": 0 } }]);
        let mut studio = raw("studio", &["art", "ink"]);
        studio["name"] = json!("Studio");
        let input = bundle(vec![art, raw("ink", &[]), studio], "studio");
        let taken_ids = BTreeSet::from([FlowId::from("art")]);
        let taken_names = BTreeSet::from(["studio".to_owned(), "Studio 2".to_owned()]);
        let plan =
            plan_bundled_flow_import(&input, &taken_ids, &taken_names).map_err(|e| e.join(" "))?;

        let [art, ink, studio] = plan.flows.as_slice() else {
            return Err("three flows".into());
        };
        let new_art = art.entry.flow_id.clone();
        assert!(new_art.as_str().starts_with("flw_") && new_art.as_str() != "art");
        let remap = |from: &str, to: &FlowId, from_name: &str, to_name: &str| BundledFlowRemap {
            from_flow_id: FlowId::from(from),
            to_flow_id: to.clone(),
            from_name: from_name.to_owned(),
            to_name: to_name.to_owned(),
        };
        assert_eq!(art.entry.remap, Some(remap("art", &new_art, "Art", "Art")));
        assert_eq!(
            (ink.entry.remap.as_ref(), ink.entry.name.as_str()),
            (None, "ink")
        );
        let studio_id = FlowId::from("studio");
        assert_eq!(
            studio.entry.remap,
            Some(remap("studio", &studio_id, "Studio", "Studio 3"))
        );
        assert_eq!(
            (plan.root_flow_id, studio.config.name.as_str()),
            (studio_id, "Studio 3")
        );
        let runs = |f: &PlannedBundledFlow| -> Vec<String> {
            (f.config.subflow_nodes.iter().flatten())
                .map(|s| s.flow_id.to_string())
                .collect()
        };
        assert_eq!(runs(studio), vec![new_art.to_string(), "ink".to_owned()]);
        assert_eq!(runs(art), vec!["outside".to_owned()]);

        let quarantine = &art.entry.quarantine;
        assert_eq!(
            quarantine.unreviewed_code_node_ids,
            vec![flow_contracts::NodeId::from("shape")]
        );
        assert_eq!(
            quarantine.requested_write_switch_node_ids,
            vec![flow_contracts::NodeId::from("writer")]
        );
        let code = art.config.code_nodes.iter().flatten().map(|c| c.reviewed);
        let agents = art.config.agents.iter().map(|a| {
            a.overrides
                .as_ref()
                .and_then(|o| o.plugins.as_ref())
                .and_then(|m| m.get(&flow_contracts::PluginId::new("notes")))
                .and_then(|p| p.switches.as_ref())
                .and_then(|s| s.0.get("save_notes"))
                .copied()
        });
        assert_eq!(
            (code.collect::<Vec<_>>(), agents.collect::<Vec<_>>()),
            (vec![false], vec![Some(false)])
        );
        Ok(())
    }

    #[test]
    fn the_typescript_twins_hold_the_same_limits() -> TestResult {
        let ts = [
            include_str!("../../../packages/domain/src/definitionParsers.ts"),
            include_str!("../../../packages/domain/src/definitionRegistry.ts"),
            include_str!("../../../packages/domain/src/expandedPipeline.ts"),
        ]
        .concat();
        for (name, value) in [
            ("MAX_BUNDLE_FLOWS", MAX_BUNDLE_FLOWS),
            (
                "EXPANDED_PIPELINE_AUTO_FOLD_NODES",
                flow_contracts::EXPANDED_PIPELINE_AUTO_FOLD_NODES,
            ),
            (
                "FLOW_TREE_BUNDLE_SCHEMA_VERSION",
                usize::try_from(FLOW_TREE_BUNDLE_SCHEMA_VERSION)?,
            ),
        ] {
            let line = format!("export const {name}: number = {value};");
            assert!(ts.contains(&line), "{line}");
        }
        Ok(())
    }
}
