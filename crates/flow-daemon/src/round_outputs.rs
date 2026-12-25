//! Checked session round output files (`CONTEXT-02D`).
//!
//! When a session step unit passes its output check in `session_driver::finish_run`, each
//! succeeded node of the run belonging to the step writes a copy of its checked output under
//! `<workspace>/.prometheon/sessions/<session_id>/rounds/<round>/` via
//! [`WorkspacePaths::session_round_dir`] and [`WorkspacePaths::session_round_output_file`]:
//! `<node_id>.json` for `Data`, `Verdict`, and `Cards`; `<node_id>.md` for `Text` (and textual
//! `Code` / `Any`); no file for `Asset`. Key-shaped values are masked before a file is written.
//! The workspace SQLite store remains the record of truth.
//!
//! A code step's value is also what it changed (CHANGES-04F): the newest change set of the step
//! in the round, at its last node, gives `<last node id>.json` (summary, files, lines, commit)
//! and that node's value in the round's flow context. A step that changed nothing has neither.

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    fs::OpenOptions,
    io::{ErrorKind, Write},
    num::NonZeroU32,
    path::{Component, Path, PathBuf},
};

use flow_contracts::{
    AgentId, CardExecutionState, ChangeSetRecord, EventPayload, FlowGraph, FlowTurnDef, FlowValue,
    NodeId, NodeKind, NodeRunStatus, OutputContract, OutputKind, PortId, RunDetailsResponse, RunId,
    Session, SessionEvent, SessionId, TurnId, WorkspacePaths, ports,
};
use flow_engine::{
    dashboard_pins::RoundOutputSample,
    flow_context::{changes_value, node_contract},
    mask_json_text, mask_secrets,
    output_checks::{is_result_envelope, verdict_approval},
    session_engine::state::PlannedTurn,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Row;

use crate::{
    db::WorkspaceDb, error::DaemonError, run_manager::RunManager, session_driver::verdict_note,
    storage_compat::create_private_dirs, trial_runs::extract_value_and_cards,
    workspace_stores::WorkspaceStore,
};

#[derive(Deserialize)]
struct StoredAgentSnapshot {
    output_contract: OutputContract,
}

/// One node's checked output formatted for its session round folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeRoundOutput {
    pub node_id: NodeId,
    /// `true` writes `<node_id>.json`; `false` writes `<node_id>.md`.
    pub structured: bool,
    pub body: String,
}

/// Inputs for persisting a checked step unit's node outputs into the session's round folder.
pub struct StepRoundWrite<'a> {
    pub store: &'a WorkspaceStore,
    pub runs: &'a RunManager,
    pub session_id: &'a SessionId,
    pub turn_id: &'a TurnId,
    pub round: u32,
    pub graph: &'a FlowGraph,
    pub step: &'a FlowTurnDef,
    pub known_agents: &'a BTreeMap<AgentId, OutputContract>,
    pub details: &'a RunDetailsResponse,
}

/// A round file's body with each key-shaped value replaced by the mark (MASKING); a `.json`
/// body still parses.
fn prepare_round_file_body(structured: bool, body: String) -> String {
    let masked = if structured {
        mask_json_text(&body)
    } else {
        mask_secrets(&body)
    };
    match masked {
        Cow::Borrowed(_) => body,
        Cow::Owned(masked) => masked,
    }
}

/// Purely extracts and formats the round output files for every succeeded node of `details` that
/// belongs to `step` (excluding `step.check_by`, `Asset` nodes, and structural nodes). A code
/// node that `changes` names as its last node also writes `<node_id>.json` with its value.
#[must_use]
pub fn extract_step_round_outputs(
    graph: &FlowGraph,
    step: &FlowTurnDef,
    work_contracts: &HashMap<NodeId, OutputContract>,
    agent_contracts: &BTreeMap<AgentId, OutputContract>,
    changes: Option<&ChangeSetRecord>,
    details: &RunDetailsResponse,
) -> Vec<NodeRoundOutput> {
    let mut out: Vec<NodeRoundOutput> = Vec::new();
    for snap in &details.nodes {
        if snap.status != NodeRunStatus::Succeeded
            || snap.outputs.is_empty()
            || snap.outputs.values().all(FlowValue::is_skip)
        {
            continue;
        }
        let Some(graph_node) = graph.nodes.iter().find(|n| n.id == snap.node_id) else {
            continue;
        };
        let in_step =
            graph_node.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(&step.id);
        if !in_step || step.check_by.as_ref() == Some(&snap.node_id) {
            continue;
        }
        let agent_contract = work_contracts.get(&snap.node_id).or_else(|| {
            if let NodeKind::Agent {
                agent_id: Some(aid),
                ..
            } = &graph_node.kind
            {
                agent_contracts.get(aid)
            } else {
                None
            }
        });
        let Some(contract) = node_contract(graph_node, agent_contract, step.output_kind) else {
            continue;
        };
        let formatted = match contract.kind() {
            OutputKind::Asset => None,
            OutputKind::Data => format_data_output(&snap.outputs),
            OutputKind::Verdict => format_verdict_output(&snap.outputs),
            OutputKind::Cards => format_cards_output(&snap.outputs),
            OutputKind::Text | OutputKind::Code | OutputKind::Any => {
                format_text_output(&snap.outputs)
            }
        };
        let changed = changes
            .filter(|_| contract.kind() == OutputKind::Code)
            .filter(|c| c.last_node_id.as_ref() == Some(&snap.node_id))
            .and_then(|c| serde_json::to_value(changes_value(c, None)).ok())
            .and_then(|value| pretty_json_line(&value));
        for (structured, body) in formatted.into_iter().chain(changed) {
            let item = NodeRoundOutput {
                node_id: snap.node_id.clone(),
                structured,
                body: prepare_round_file_body(structured, body),
            };
            let same =
                |e: &&mut NodeRoundOutput| e.node_id == item.node_id && e.structured == structured;
            match out.iter_mut().find(same) {
                Some(existing) => *existing = item,
                None => out.push(item),
            }
        }
    }
    out
}

/// The newest change set of `turn_id` in `round` that names the node giving the step's value.
fn newest_change_set<'a>(
    all: &'a [ChangeSetRecord],
    turn_id: &TurnId,
    round: u32,
) -> Option<&'a ChangeSetRecord> {
    (all.iter().rev())
        .find(|c| &c.turn_id == turn_id && c.round == round && c.last_node_id.is_some())
}

fn pretty_json_line(value: &Value) -> Option<(bool, String)> {
    serde_json::to_string_pretty(value)
        .ok()
        .map(|s| (true, format!("{s}\n")))
}

fn format_data_output(outputs: &BTreeMap<PortId, FlowValue>) -> Option<(bool, String)> {
    if let Some(FlowValue::Json(value)) = extract_value_and_cards(OutputKind::Data, outputs).0 {
        pretty_json_line(&value)
    } else {
        None
    }
}

fn format_verdict_output(outputs: &BTreeMap<PortId, FlowValue>) -> Option<(bool, String)> {
    let raw = extract_value_and_cards(OutputKind::Verdict, outputs).0?;
    if let FlowValue::Json(Value::Object(map)) = &raw {
        return pretty_json_line(&Value::Object(map.clone()));
    }
    let normalized = if let Some(passed) = verdict_approval(&raw) {
        let findings: Vec<String> = if passed {
            Vec::new()
        } else {
            verdict_note(Some(&raw), false).into_iter().collect()
        };
        json!({
            "verdict": if passed { "pass" } else { "fail" },
            "passed": passed,
            "findings": findings,
        })
    } else if let FlowValue::Text(text) = raw {
        json!({ "text": text })
    } else if let FlowValue::Json(value) = raw {
        json!({ "value": value })
    } else {
        return None;
    };
    pretty_json_line(&normalized)
}

fn format_cards_output(outputs: &BTreeMap<PortId, FlowValue>) -> Option<(bool, String)> {
    if let Some(FlowValue::Text(s)) = outputs.get(&PortId::from(ports::HARNESS_OUT_TEXT))
        && !s.trim().is_empty()
        && let Ok(val) = serde_json::from_str::<Value>(s.trim())
        && !is_result_envelope(&val)
    {
        return pretty_json_line(&val);
    }
    let (raw_val, drafts) = extract_value_and_cards(OutputKind::Cards, outputs);
    if let Some(FlowValue::Json(value)) = raw_val {
        return pretty_json_line(&value);
    }
    (!drafts.is_empty())
        .then(|| serde_json::to_value(&drafts).ok())
        .flatten()
        .and_then(|v| pretty_json_line(&v))
}

fn format_text_output(outputs: &BTreeMap<PortId, FlowValue>) -> Option<(bool, String)> {
    if let Some(FlowValue::Text(text)) = outputs.get(&PortId::from(ports::HARNESS_OUT_TEXT))
        && !text.trim().is_empty()
    {
        Some((false, text.clone()))
    } else {
        None
    }
}

/// Refuses any symbolic link or non-directory ancestor along `target` below `workspace_root`.
fn ensure_no_symlink_ancestors(workspace_root: &Path, target: &Path) -> Result<(), String> {
    let rel = target.strip_prefix(workspace_root).map_err(|_| {
        format!(
            "{} is outside {}",
            target.display(),
            workspace_root.display()
        )
    })?;
    let mut cur = workspace_root.to_path_buf();
    for component in rel.components() {
        match component {
            Component::Normal(seg) => cur.push(seg),
            Component::Prefix(_)
            | Component::RootDir
            | Component::CurDir
            | Component::ParentDir => {
                return Err(format!(
                    "{} contains a disallowed path segment",
                    target.display()
                ));
            }
        }
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(format!("{} is a symbolic link", cur.display()));
            }
            Ok(meta) if !meta.file_type().is_dir() => {
                return Err(format!("{} is not a directory", cur.display()));
            }
            Ok(_) => {}
            Err(err) if err.kind() == ErrorKind::NotFound => break,
            Err(err) => return Err(format!("could not inspect {}: {err}", cur.display())),
        }
    }
    Ok(())
}

fn ensure_safe_target_slot(target: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(target) {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(format!("{} is a symbolic link", target.display()))
        }
        Ok(meta) if !meta.file_type().is_file() => {
            Err(format!("{} is not a regular file", target.display()))
        }
        Ok(_) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("could not inspect {}: {err}", target.display())),
    }
}

/// Atomically writes `outputs` into `paths.session_round_dir(session_id, round)` after verifying
/// every ancestor component for symlinks and confirming `canonicalize(round_dir)` stays inside
/// `canonicalize(paths.root)` (`<workspace>/.prometheon`).
pub fn write_round_outputs_sync(
    paths: &WorkspacePaths,
    session_id: &SessionId,
    round: NonZeroU32,
    outputs: &[NodeRoundOutput],
) -> Result<Vec<PathBuf>, String> {
    if outputs.is_empty() {
        return Ok(Vec::new());
    }
    let round_dir = paths
        .session_round_dir(session_id, round)
        .ok_or_else(|| format!("invalid session id '{session_id}'"))?;
    if !paths.root.starts_with(&paths.workspace_root) || !round_dir.starts_with(&paths.root) {
        return Err("round directory lies outside workspace .prometheon folder".to_owned());
    }

    let mut targets = Vec::with_capacity(outputs.len());
    for item in outputs {
        let target = paths
            .session_round_output_file(session_id, round, &item.node_id, item.structured)
            .ok_or_else(|| format!("invalid node id '{}'", item.node_id))?;
        if target.parent() != Some(round_dir.as_path()) {
            return Err(format!(
                "{} is not directly inside {}",
                target.display(),
                round_dir.display()
            ));
        }
        targets.push((target, item.body.as_bytes()));
    }

    ensure_no_symlink_ancestors(&paths.workspace_root, &round_dir)?;
    if std::fs::symlink_metadata(&round_dir).is_ok() {
        for (target, _) in &targets {
            ensure_safe_target_slot(target)?;
        }
    }

    create_private_dirs(&round_dir)
        .map_err(|err| format!("could not create {}: {err}", round_dir.display()))?;
    ensure_no_symlink_ancestors(&paths.workspace_root, &round_dir)?;

    let canon = |p: &Path| {
        std::fs::canonicalize(p)
            .map_err(|err| format!("could not canonicalize {}: {err}", p.display()))
    };
    let (canon_ws, canon_root, canon_round) = (
        canon(&paths.workspace_root)?,
        canon(&paths.root)?,
        canon(&round_dir)?,
    );
    if !canon_root.starts_with(&canon_ws) || !canon_round.starts_with(&canon_root) {
        return Err(format!(
            "{} resolves outside {}",
            round_dir.display(),
            paths.root.display()
        ));
    }
    for (target, _) in &targets {
        ensure_safe_target_slot(target)?;
    }

    let mut staged: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(targets.len());
    for (target, bytes) in &targets {
        let name = target
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("invalid file name {}", target.display()))?;
        let tmp_path = round_dir.join(format!(".{name}.{}.tmp", uuid::Uuid::new_v4()));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let res = opts
            .open(&tmp_path)
            .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()));
        if let Err(err) = res {
            let _ = std::fs::remove_file(&tmp_path);
            cleanup_staged(&staged);
            return Err(format!("could not write {}: {err}", target.display()));
        }
        staged.push((tmp_path, target.clone()));
    }

    if let Err(why) = ensure_no_symlink_ancestors(&paths.workspace_root, &round_dir) {
        cleanup_staged(&staged);
        return Err(why);
    }

    let mut written = Vec::with_capacity(staged.len());
    for idx in 0..staged.len() {
        let (tmp_path, target) = &staged[idx];
        if let Err(why) = ensure_safe_target_slot(target) {
            cleanup_staged(&staged[idx..]);
            return Err(why);
        }
        if let Err(err) = std::fs::rename(tmp_path, target) {
            let _ = std::fs::remove_file(tmp_path);
            cleanup_staged(&staged[idx + 1..]);
            return Err(format!("could not place {}: {err}", target.display()));
        }
        written.push(target.clone());
    }
    Ok(written)
}

fn cleanup_staged(staged: &[(PathBuf, PathBuf)]) {
    for (tmp, _) in staged {
        let _ = std::fs::remove_file(tmp);
    }
}

async fn load_node_work_contracts(
    db: &WorkspaceDb,
    run_id: &RunId,
    session_id: &SessionId,
    turn_id: &TurnId,
    finished_at_ms: Option<u64>,
) -> Result<HashMap<NodeId, OutputContract>, DaemonError> {
    let rows = sqlx::query(
        "SELECT node_id, agent_snapshot_json FROM invocations
         WHERE kind = 'work'
           AND (run_id = ?1 OR (session_id = ?2 AND turn_id = ?3 AND (?4 IS NULL OR started_at_utc_ms <= ?4)))
         ORDER BY (run_id = ?1) ASC, started_at_utc_ms ASC, iteration ASC, id ASC",
    )
    .bind(run_id.as_str())
    .bind(session_id.as_str())
    .bind(turn_id.as_str())
    .bind(finished_at_ms.and_then(|ms| i64::try_from(ms).ok()))
    .fetch_all(db.pool())
    .await?;

    let mut contracts = HashMap::new();
    for row in rows {
        let node_id: String = row.try_get("node_id")?;
        if let Some(raw) = row.try_get::<Option<String>, _>("agent_snapshot_json")?
            && let Ok(snap) = serde_json::from_str::<StoredAgentSnapshot>(&raw)
        {
            contracts.insert(NodeId::new(node_id), snap.output_contract);
        }
    }
    Ok(contracts)
}

/// Extracts and atomically writes checked round output files for a passing step unit, returning a
/// calm activity note on `Err` so `session_driver::finish_run` never fails the step.
pub async fn record_checked_step_outputs(ctx: StepRoundWrite<'_>) -> Result<Vec<PathBuf>, String> {
    let Some(round) = NonZeroU32::new(ctx.round) else {
        return Err("Round output files were not written: round number was zero".to_owned());
    };
    let work_contracts = load_node_work_contracts(
        ctx.store.db(),
        &ctx.details.summary.run_id,
        ctx.session_id,
        ctx.turn_id,
        ctx.details.summary.finished_at_ms,
    )
    .await
    .unwrap_or_default();

    let needs_lookup = ctx.details.nodes.iter().any(|s| {
        s.status == NodeRunStatus::Succeeded
            && !work_contracts.contains_key(&s.node_id)
            && ctx.graph.nodes.iter().any(|n| {
                n.id == s.node_id
                    && n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(&ctx.step.id)
                    && matches!(&n.kind, NodeKind::Agent { agent_id: Some(id), .. } if !ctx.known_agents.contains_key(id))
            })
    });
    let fallback = if needs_lookup {
        ctx.runs
            .agent_contracts(&ctx.store.paths().workspace_root)
            .await
            .ok()
    } else {
        None
    };
    let agents = fallback.as_ref().unwrap_or(ctx.known_agents);
    let all = ctx.store.db().list_change_sets(ctx.session_id).await;
    let all = all.unwrap_or_default();
    let changes = newest_change_set(&all, ctx.turn_id, round.get());
    let outputs = extract_step_round_outputs(
        ctx.graph,
        ctx.step,
        &work_contracts,
        agents,
        changes,
        ctx.details,
    );
    if outputs.is_empty() {
        return Ok(Vec::new());
    }

    let (paths, sid) = (ctx.store.paths().clone(), ctx.session_id.clone());
    let written = tokio::task::spawn_blocking(move || {
        write_round_outputs_sync(&paths, &sid, round, &outputs)
    })
    .await
    .map_err(|err| format!("background write task failed: {err}"))
    .and_then(|res| res);

    if let Err(why) = &written {
        tracing::warn!(session = %ctx.session_id, turn = %ctx.turn_id, round = round.get(), error = %why, "round output files were not written");
    }
    written.map_err(|why| format!("Round {} output files were not written: {why}", round.get()))
}

/// Loads the checked [`RoundOutputSample`]s of `round` in completion order strictly from the
/// workspace SQLite store (never reading any file from `<workspace>/.prometheon/sessions/.../rounds`).
/// The sample of a code node that its step's newest change set of the round names as its last
/// node holds that change set's value, with what the node said as its text.
pub async fn load_checked_round_samples(
    db: &WorkspaceDb,
    graph: &FlowGraph,
    session: &Session,
    round: NonZeroU32,
) -> Result<Vec<RoundOutputSample>, DaemonError> {
    let turns = graph.ui_meta.as_ref().map_or(&[][..], |m| &m.turns);
    let planned: Vec<PlannedTurn> = session
        .turns
        .iter()
        .filter_map(|t| {
            let sid = t.step_id.as_ref()?;
            let step = turns.iter().find(|s| &s.id == sid)?.clone();
            Some(PlannedTurn {
                turn_id: t.id.clone(),
                step,
            })
        })
        .collect();

    let rows = sqlx::query(
        "SELECT seq, payload_json FROM events
         WHERE session_id = ?1 AND kind = 'session.step_run_finished' ORDER BY seq ASC",
    )
    .bind(session.id.as_str())
    .fetch_all(db.pool())
    .await?;
    let mut run_seq: HashMap<RunId, i64> = HashMap::new();
    for row in rows {
        let payload: String = row.try_get("payload_json")?;
        if let Ok(EventPayload::Session(SessionEvent::StepRunFinished { run_id, .. })) =
            serde_json::from_str(&payload)
        {
            run_seq.insert(run_id, row.try_get("seq")?);
        }
    }

    let mut cps: Vec<_> = db
        .list_checkpoints(&session.id)
        .await?
        .into_iter()
        .filter(|cp| cp.state == CardExecutionState::Succeeded && cp.round == Some(round.get()))
        .collect();
    cps.sort_by_key(|cp| {
        let seq = cp
            .run_id
            .as_ref()
            .and_then(|r| run_seq.get(r).copied())
            .unwrap_or(i64::MAX);
        (
            seq,
            cp.updated_at_utc_ms,
            cp.turn_id.clone(),
            cp.card_id.clone(),
            cp.attempt,
        )
    });

    let change_sets = db.list_change_sets(&session.id).await?;
    let mut samples = Vec::new();
    for cp in cps {
        let from = samples.len();
        let Some(run_id) = &cp.run_id else { continue };
        let Some(details) = db.get_run_details(run_id).await? else {
            continue;
        };
        let step = planned
            .iter()
            .find(|p| p.turn_id == cp.turn_id)
            .map(|p| &p.step);
        for sample in crate::dashboard_recorder::run_samples(
            db,
            graph,
            &planned,
            Some(&session.id),
            Some(&cp.turn_id),
            &details,
        )
        .await?
        {
            if step.is_none_or(|s| {
                sample.step_id.as_ref() == Some(&s.id)
                    && s.check_by.as_ref() != sample.node_id.as_ref()
            }) {
                samples.push(sample);
            }
        }
        let Some(changes) = (cp.card_id.is_none())
            .then(|| newest_change_set(&change_sets, &cp.turn_id, round.get()))
            .flatten()
        else {
            continue;
        };
        let code = |s: &&mut RoundOutputSample| {
            s.node_id == changes.last_node_id
                && s.contract.as_ref().map(OutputContract::kind) == Some(OutputKind::Code)
        };
        if let Some(sample) = samples[from..].iter_mut().rev().find(code) {
            let said = &sample.value;
            let text = said
                .as_str()
                .map_or_else(|| said.to_string(), str::to_owned);
            sample.value = serde_json::to_value(changes_value(changes, Some(text)))?;
        }
    }
    Ok(samples)
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        AssetHandle, AssetKind, Blake3Hash, FlowConfigFile, FlowEngineBackend as _,
        NodeExecutionSnapshot, QuotaStatus, RunStatus, RunSummary, TokenUsage,
    };
    use flow_engine::TurnRoundFlowEngine;

    use super::*;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn snap(
        node_id: &str,
        status: NodeRunStatus,
        outputs: Vec<(&str, FlowValue)>,
    ) -> NodeExecutionSnapshot {
        NodeExecutionSnapshot {
            node_id: NodeId::from(node_id),
            status,
            iteration: 1,
            token_usage: TokenUsage::default(),
            quota_status: QuotaStatus::Healthy,
            break_reason: None,
            outputs: outputs
                .into_iter()
                .map(|(p, v)| (PortId::from(p), v))
                .collect(),
            log_asset: None,
            error: None,
            composed_prompt: None,
        }
    }

    fn dummy_details(nodes: Vec<NodeExecutionSnapshot>) -> RunDetailsResponse {
        RunDetailsResponse {
            summary: RunSummary {
                run_id: RunId::new("run_1"),
                flow_id: flow_contracts::FlowId::from("flw_test"),
                status: RunStatus::Succeeded,
                started_at_ms: 1,
                finished_at_ms: Some(2),
                total_tokens: TokenUsage::default(),
            },
            nodes,
            result_branches: None,
        }
    }

    #[test]
    fn extract_step_round_outputs_formats_json_and_md_and_skips_asset_and_foreign_nodes()
    -> TestResult {
        let cfg: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1,
            "flow_id": "flw_round_extract",
            "name": "Extract",
            "description": "",
            "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 12, "y": 0}},
            "turns": [
                {"id": "s_one", "order_index": 1, "title": "One", "description": "", "output_kind": "Text", "check_by": "n_checker"},
                {"id": "s_two", "order_index": 2, "title": "Two", "description": "", "output_kind": "Text"}
            ],
            "inputs": [],
            "loops": [],
            "agents": [
                {"node_id": "n_data", "label": "Data", "agent_id": "agt_data", "turn_id": "s_one", "position": {"x": 1, "y": 0}},
                {"node_id": "n_verdict_text", "label": "QA Text", "agent_id": "agt_verdict", "turn_id": "s_one", "position": {"x": 2, "y": 0}},
                {"node_id": "n_verdict_json", "label": "QA JSON", "agent_id": "agt_verdict", "turn_id": "s_one", "position": {"x": 3, "y": 0}},
                {"node_id": "n_cards", "label": "Planner", "agent_id": "agt_cards", "turn_id": "s_one", "position": {"x": 4, "y": 0}},
                {"node_id": "n_text_override", "label": "Override", "agent_id": "agt_data", "output_kind": "Text", "turn_id": "s_one", "position": {"x": 5, "y": 0}},
                {"node_id": "n_asset", "label": "Artist", "agent_id": "agt_asset", "turn_id": "s_one", "position": {"x": 6, "y": 0}},
                {"node_id": "n_checker", "label": "Checker", "agent_id": "agt_verdict", "turn_id": "s_one", "position": {"x": 7, "y": 0}},
                {"node_id": "n_other_step", "label": "Other", "agent_id": "agt_text", "turn_id": "s_two", "position": {"x": 8, "y": 0}}
            ],
            "code_nodes": [
                {
                    "node_id": "c_asset",
                    "label": "Asset Script",
                    "language": "Shell",
                    "script": "echo '{\"path\":\"a.png\"}'",
                    "output_kind": "Asset",
                    "writes_code": false,
                    "timeout_secs": 10,
                    "env_names": [],
                    "reviewed": true,
                    "turn_id": "s_one",
                    "position": {"x": 9, "y": 0}
                }
            ],
            "connections": [
                {"id": "e1", "from_node": "start", "from_port": "out", "to_node": "n_data", "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff"}
            ]
        }))?;
        let graph = TurnRoundFlowEngine.compile_config_to_graph(&cfg)?;
        let step = cfg.turns.first().ok_or("missing s_one")?;

        let agents: BTreeMap<AgentId, OutputContract> = BTreeMap::from([
            (
                AgentId::new("agt_data"),
                serde_json::from_value(json!({
                    "kind": "data",
                    "json_schema": null,
                    "fields": [{"name": "price", "field_type": "number", "required": true}]
                }))?,
            ),
            (AgentId::new("agt_verdict"), OutputContract::Verdict),
            (
                AgentId::new("agt_cards"),
                OutputContract::Cards {
                    placeholder_note: None,
                },
            ),
            (
                AgentId::new("agt_asset"),
                OutputContract::Asset {
                    accepted_mimes: Vec::new(),
                },
            ),
            (
                AgentId::new("agt_text"),
                OutputContract::Text {
                    expected_files: Vec::new(),
                },
            ),
        ]);

        let asset_handle = AssetHandle {
            hash: Blake3Hash::new("cd".repeat(32)),
            kind: AssetKind::Image,
            mime: "image/png".to_owned(),
            size_bytes: 128,
            filename: "cover.png".to_owned(),
            producer_node: NodeId::from("n_asset"),
        };
        let cli_envelope = FlowValue::Json(json!({"type": "result", "result": "ignored"}));
        let details = dummy_details(vec![
            snap(
                "start",
                NodeRunStatus::Succeeded,
                vec![("out", FlowValue::Text("go".into()))],
            ),
            snap(
                "n_data",
                NodeRunStatus::Succeeded,
                vec![
                    (ports::HARNESS_OUT_RESULT, cli_envelope.clone()),
                    (
                        ports::HARNESS_OUT_TEXT,
                        FlowValue::Text(
                            r#"{"price":12,"currency":"EUR","extra":{"ok":true}}"#.into(),
                        ),
                    ),
                ],
            ),
            snap(
                "n_verdict_text",
                NodeRunStatus::Succeeded,
                vec![(
                    ports::HARNESS_OUT_TEXT,
                    FlowValue::Text("rejected\nMissing refund test".into()),
                )],
            ),
            snap(
                "n_verdict_json",
                NodeRunStatus::Succeeded,
                vec![(
                    ports::HARNESS_OUT_TEXT,
                    FlowValue::Text(r#"{"verdict":"approved","findings":[]}"#.into()),
                )],
            ),
            snap(
                "n_cards",
                NodeRunStatus::Succeeded,
                vec![
                    (ports::HARNESS_OUT_RESULT, cli_envelope),
                    (
                        ports::HARNESS_OUT_TEXT,
                        FlowValue::Text(r#"[{"title":"Card A","brief":"Do A"}]"#.into()),
                    ),
                ],
            ),
            snap(
                "n_text_override",
                NodeRunStatus::Succeeded,
                vec![(
                    ports::HARNESS_OUT_TEXT,
                    FlowValue::Text("# Report\nAll clear.".into()),
                )],
            ),
            snap(
                "n_asset",
                NodeRunStatus::Succeeded,
                vec![
                    (ports::HARNESS_OUT_ASSET, FlowValue::Asset(asset_handle)),
                    (
                        ports::HARNESS_OUT_TEXT,
                        FlowValue::Text("Generated cover.png".into()),
                    ),
                ],
            ),
            snap(
                "c_asset",
                NodeRunStatus::Succeeded,
                vec![
                    (
                        ports::HARNESS_OUT_RESULT,
                        FlowValue::Json(json!({"path": "a.png"})),
                    ),
                    (ports::HARNESS_OUT_TEXT, FlowValue::Text("a.png".into())),
                ],
            ),
            snap(
                "n_checker",
                NodeRunStatus::Succeeded,
                vec![(ports::HARNESS_OUT_TEXT, FlowValue::Text("approved".into()))],
            ),
            snap(
                "n_other_step",
                NodeRunStatus::Succeeded,
                vec![(ports::HARNESS_OUT_TEXT, FlowValue::Text("other".into()))],
            ),
        ]);

        let extracted =
            extract_step_round_outputs(&graph, step, &HashMap::new(), &agents, None, &details);
        let by_id: BTreeMap<&str, &NodeRoundOutput> =
            extracted.iter().map(|o| (o.node_id.as_str(), o)).collect();

        assert_eq!(
            by_id.keys().copied().collect::<Vec<_>>(),
            vec![
                "n_cards",
                "n_data",
                "n_text_override",
                "n_verdict_json",
                "n_verdict_text",
            ]
        );

        let data_out = by_id.get("n_data").ok_or("n_data")?;
        assert!(data_out.structured && data_out.body.contains('\n'));
        assert_eq!(
            serde_json::from_str::<Value>(&data_out.body)?,
            json!({"price": 12, "currency": "EUR", "extra": {"ok": true}})
        );

        let v_text = by_id.get("n_verdict_text").ok_or("n_verdict_text")?;
        assert!(v_text.structured);
        assert_eq!(
            serde_json::from_str::<Value>(&v_text.body)?,
            json!({"verdict": "fail", "passed": false, "findings": ["Missing refund test"]})
        );

        let v_json = by_id.get("n_verdict_json").ok_or("n_verdict_json")?;
        assert!(v_json.structured);
        assert_eq!(
            serde_json::from_str::<Value>(&v_json.body)?,
            json!({"verdict": "approved", "findings": []})
        );

        let cards_out = by_id.get("n_cards").ok_or("n_cards")?;
        assert!(cards_out.structured);
        assert_eq!(
            serde_json::from_str::<Value>(&cards_out.body)?,
            json!([{"title": "Card A", "brief": "Do A"}])
        );

        let text_out = by_id.get("n_text_override").ok_or("n_text_override")?;
        assert!(!text_out.structured);
        assert_eq!(text_out.body, "# Report\nAll clear.");
        Ok(())
    }

    /// A key of the first shipped shape, made up at run time.
    fn made_up_key() -> TestResult<String> {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../definitions/secret-patterns.json");
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
        let shape = &doc["key_shapes"][0];
        let prefix = shape["prefix"].as_str().ok_or("no prefix")?;
        let len = usize::try_from(shape["min_length"].as_u64().ok_or("no min_length")?)?;
        Ok(format!("{prefix}7{}", "k".repeat(len + 4)))
    }

    #[test]
    fn round_files_are_written_masked_and_a_json_file_still_parses() -> TestResult {
        let (key, mark) = (made_up_key()?, flow_engine::SECRET_REMOVED_MARK);
        let data =
            json!({ "note": format!("use {key}"), "NEXT_PAGE_TOKEN": 12_345_678_901_234_567_u64 });
        let (structured, body) = pretty_json_line(&data).ok_or("pretty")?;
        let back: Value = serde_json::from_str(&prepare_round_file_body(structured, body))?;
        assert_eq!(back["note"], format!("use {mark}"));
        assert_eq!(back["NEXT_PAGE_TOKEN"], mark);
        let md = prepare_round_file_body(false, format!("# Report\n{key}\n"));
        assert_eq!(md, format!("# Report\n{mark}\n"));
        Ok(())
    }

    #[test]
    fn write_round_outputs_sync_overwrites_same_round_preserves_round_one_and_leaves_no_tmp()
    -> TestResult {
        let tmp = tempfile::TempDir::new()?;
        let ws = tmp.path().join("ws");
        std::fs::create_dir_all(&ws)?;
        let paths = WorkspacePaths::of(&ws);
        let sid = SessionId::new("ses_round_test");
        let r1 = NonZeroU32::MIN;
        let r2 = NonZeroU32::MIN.saturating_add(1);

        let first_card = vec![
            NodeRoundOutput {
                node_id: NodeId::from("n_data"),
                structured: true,
                body: "{\n  \"price\": 10\n}\n".to_owned(),
            },
            NodeRoundOutput {
                node_id: NodeId::from("n_notes"),
                structured: false,
                body: "First note".to_owned(),
            },
        ];
        write_round_outputs_sync(&paths, &sid, r1, &first_card)?;

        let second_card = vec![NodeRoundOutput {
            node_id: NodeId::from("n_data"),
            structured: true,
            body: "{\n  \"price\": 25,\n  \"card\": \"K-2\"\n}\n".to_owned(),
        }];
        write_round_outputs_sync(&paths, &sid, r1, &second_card)?;

        let round_two = vec![NodeRoundOutput {
            node_id: NodeId::from("n_data"),
            structured: true,
            body: "{\n  \"price\": 40,\n  \"card\": \"K-2\"\n}\n".to_owned(),
        }];
        write_round_outputs_sync(&paths, &sid, r2, &round_two)?;

        let r1_dir = paths.session_round_dir(&sid, r1).ok_or("r1_dir")?;
        let r2_dir = paths.session_round_dir(&sid, r2).ok_or("r2_dir")?;
        assert_eq!(
            serde_json::from_str::<Value>(&std::fs::read_to_string(r1_dir.join("n_data.json"))?)?,
            json!({"price": 25, "card": "K-2"})
        );
        assert_eq!(
            std::fs::read_to_string(r1_dir.join("n_notes.md"))?,
            "First note"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&std::fs::read_to_string(r2_dir.join("n_data.json"))?)?,
            json!({"price": 40, "card": "K-2"})
        );

        for dir in [&r1_dir, &r2_dir] {
            for entry in std::fs::read_dir(dir)? {
                let name = entry?.file_name().to_string_lossy().into_owned();
                assert!(!name.ends_with(".tmp"), "leftover temp file {name}");
            }
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn write_round_outputs_sync_refuses_symlinks_on_every_ancestor_and_target() -> TestResult {
        use std::os::unix::fs::symlink;

        let sample = vec![NodeRoundOutput {
            node_id: NodeId::from("n_quote"),
            structured: true,
            body: "{\n  \"price\": 12\n}\n".to_owned(),
        }];
        let sid = SessionId::new("ses_sym");
        let r1 = NonZeroU32::MIN;

        let ancestor_rels = [
            ".prometheon",
            ".prometheon/sessions",
            ".prometheon/sessions/ses_sym",
            ".prometheon/sessions/ses_sym/rounds",
            ".prometheon/sessions/ses_sym/rounds/1",
        ];
        for rel in ancestor_rels {
            let tmp = tempfile::TempDir::new()?;
            let ws = tmp.path().join("ws");
            let outside = tmp.path().join("outside");
            std::fs::create_dir_all(&ws)?;
            std::fs::create_dir_all(&outside)?;
            let link_at = ws.join(rel);
            if let Some(parent) = link_at.parent() {
                std::fs::create_dir_all(parent)?;
            }
            symlink(&outside, &link_at)?;

            let paths = WorkspacePaths::of(&ws);
            let res = write_round_outputs_sync(&paths, &sid, r1, &sample);
            assert!(res.is_err(), "expected refusal for symlink at {rel}");
            assert_eq!(
                std::fs::read_dir(&outside)?.count(),
                0,
                "nothing may be written into outside target when {rel} is a symlink"
            );
        }

        let tmp = tempfile::TempDir::new()?;
        let ws = tmp.path().join("ws");
        let outside_file = tmp.path().join("outside.json");
        std::fs::write(&outside_file, "untouched")?;
        let paths = WorkspacePaths::of(&ws);
        let r1_dir = paths.session_round_dir(&sid, r1).ok_or("r1_dir")?;
        std::fs::create_dir_all(&r1_dir)?;
        symlink(&outside_file, r1_dir.join("n_quote.json"))?;

        let res = write_round_outputs_sync(&paths, &sid, r1, &sample);
        assert!(
            res.is_err(),
            "expected refusal when target file is a symlink"
        );
        assert_eq!(std::fs::read_to_string(&outside_file)?, "untouched");
        Ok(())
    }

    #[test]
    fn write_round_outputs_sync_refuses_unsafe_ids_and_file_ancestors() -> TestResult {
        let tmp = tempfile::TempDir::new()?;
        let ws = tmp.path().join("ws");
        std::fs::create_dir_all(&ws)?;
        let paths = WorkspacePaths::of(&ws);
        let r1 = NonZeroU32::MIN;

        let bad_node = vec![NodeRoundOutput {
            node_id: NodeId::from("../escape"),
            structured: true,
            body: "{}\n".to_owned(),
        }];
        assert!(write_round_outputs_sync(&paths, &SessionId::new("ses_1"), r1, &bad_node).is_err());

        let good_node = vec![NodeRoundOutput {
            node_id: NodeId::from("n_ok"),
            structured: true,
            body: "{}\n".to_owned(),
        }];
        assert!(
            write_round_outputs_sync(&paths, &SessionId::new("../bad"), r1, &good_node).is_err()
        );

        let session_dir = ws.join(".prometheon/sessions/ses_file_block");
        std::fs::create_dir_all(&session_dir)?;
        std::fs::write(session_dir.join("rounds"), "not a dir")?;
        assert!(
            write_round_outputs_sync(&paths, &SessionId::new("ses_file_block"), r1, &good_node)
                .is_err()
        );
        Ok(())
    }
}
