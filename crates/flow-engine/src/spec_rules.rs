//! Pure rules for multi-document project specs, deterministic version diffs,
//! linked-session progress aggregation, and contract-driven spec revision planning.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use flow_contracts::{
    AgentProfile, BoardColumn, CardId, DiffFileStatus, FieldValidationError, FlowGraph,
    FlowTurnDef, NodeKind, OutputContract, OutputKind, Session, SessionCard, SessionId,
    SessionStatus, SessionTurn, SpecCardColumnCounts, SpecDiffLine, SpecDiffLineKind, SpecDocument,
    SpecDocumentDiff, SpecId, SpecLinkedSessionSummary, SpecProgressReport, SpecVersionDiff,
    TurnId, TurnOutputRequirement, is_safe_relative_path,
};

use crate::flow_portability::collect_secret_pattern_hits;

/// Canonical filename assigned when a single-document spec is materialized in a session.
pub const DEFAULT_SPEC_DOC_PATH: &str = "product-spec.md";
const MAX_LCS_CELLS: usize = 250_000;

/// Plan produced by [`plan_spec_revision`] from declarative session, flow, and agent contracts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpecRevisionPlan {
    pub skippable_turn_ids: Vec<TurnId>,
    pub reset_turn_id: Option<TurnId>,
    pub cards_turn_ids: Vec<TurnId>,
    pub reopened_turn_ids: Vec<TurnId>,
    pub preserved_card_ids: Vec<CardId>,
    pub replaceable_card_ids: Vec<CardId>,
}

/// Normalizes a relative spec document path by converting separators to `/` and stripping `./`.
#[must_use]
pub fn normalize_spec_doc_path(raw: &str) -> String {
    let mut normalized = raw.trim().replace('\\', "/");
    while let Some(rest) = normalized.strip_prefix("./") {
        normalized = rest.to_owned();
    }
    normalized
}

fn has_allowed_spec_extension(path: &str) -> bool {
    let fp = Path::new(path);
    fp.file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| !s.is_empty())
        && fp.extension().and_then(|e| e.to_str()).is_some_and(|ext| {
            ext.eq_ignore_ascii_case("md")
                || ext.eq_ignore_ascii_case("markdown")
                || ext.eq_ignore_ascii_case("txt")
        })
}

fn val_err(field: String, code: &str, message: impl Into<String>) -> FieldValidationError {
    FieldValidationError {
        field,
        code: code.to_owned(),
        message: message.into(),
    }
}

fn push_secret_error(field: String, text: &str, errors: &mut Vec<FieldValidationError>) {
    let hits = collect_secret_pattern_hits(text);
    if !hits.is_empty() {
        errors.push(val_err(
            field,
            "forbidden_secret",
            format!(
                "Spec content must not contain credentials or secret patterns ({})",
                hits.join(", ")
            ),
        ));
    }
}

/// Validates spec documents for safe unique relative `.md`/`.markdown`/`.txt` filenames and
/// absence of secret patterns, synthesizing `product-spec.md` when `documents` is `None`.
pub fn validate_spec_documents(
    documents: Option<&[SpecDocument]>,
    markdown_body: Option<&str>,
) -> Result<Vec<SpecDocument>, Vec<FieldValidationError>> {
    let Some(docs) = documents else {
        let Some(body) = markdown_body else {
            return Err(vec![val_err(
                "documents".to_owned(),
                "missing_spec_content",
                "Either documents or markdown_body must be provided",
            )]);
        };
        let mut errors = Vec::new();
        push_secret_error("markdown_body".to_owned(), body, &mut errors);
        return if errors.is_empty() {
            Ok(vec![SpecDocument {
                path: DEFAULT_SPEC_DOC_PATH.to_owned(),
                content: body.to_owned(),
            }])
        } else {
            Err(errors)
        };
    };

    if docs.is_empty() {
        return Err(vec![val_err(
            "documents".to_owned(),
            "empty_documents",
            "Spec must include at least one document",
        )]);
    }

    let mut errors = Vec::new();
    let mut seen_lower = HashSet::with_capacity(docs.len());
    let mut normalized_docs = Vec::with_capacity(docs.len());

    for (idx, doc) in docs.iter().enumerate() {
        let normalized = normalize_spec_doc_path(&doc.path);
        let path_field = format!("documents[{idx}].path");

        if !is_safe_relative_path(&normalized) {
            errors.push(val_err(
                path_field.clone(),
                "invalid_relative_path",
                "Spec document path must be a safe relative path without '..' or root prefixes",
            ));
        } else if !has_allowed_spec_extension(&normalized) {
            errors.push(val_err(
                path_field.clone(),
                "unsupported_extension",
                "Spec document must use a .md, .markdown, or .txt extension",
            ));
        }

        let lower = normalized.to_ascii_lowercase();
        if !lower.is_empty() && !seen_lower.insert(lower) {
            errors.push(val_err(
                path_field.clone(),
                "duplicate_path",
                format!("Duplicate spec document path '{normalized}'"),
            ));
        }

        push_secret_error(path_field, &normalized, &mut errors);
        push_secret_error(
            format!("documents[{idx}].content"),
            &doc.content,
            &mut errors,
        );
        normalized_docs.push(SpecDocument {
            path: normalized,
            content: doc.content.clone(),
        });
    }

    if errors.is_empty() {
        Ok(normalized_docs)
    } else {
        Err(errors)
    }
}

/// Maps validated spec documents for session working copies: single-document specs map to
/// `product-spec.md`, while multi-document specs preserve relative paths.
#[must_use]
pub fn map_spec_documents_for_session(documents: &[SpecDocument]) -> Vec<SpecDocument> {
    if let [single] = documents {
        return vec![SpecDocument {
            path: DEFAULT_SPEC_DOC_PATH.to_owned(),
            content: single.content.clone(),
        }];
    }
    documents
        .iter()
        .map(|doc| SpecDocument {
            path: normalize_spec_doc_path(&doc.path),
            content: doc.content.clone(),
        })
        .collect()
}

fn make_diff_line(
    kind: SpecDiffLineKind,
    text: &str,
    old_idx: Option<usize>,
    new_idx: Option<usize>,
) -> SpecDiffLine {
    SpecDiffLine {
        kind,
        text: text.to_owned(),
        old_line: old_idx.map(|i| u32::try_from(i + 1).unwrap_or(u32::MAX)),
        new_line: new_idx.map(|i| u32::try_from(i + 1).unwrap_or(u32::MAX)),
    }
}

fn diff_lines(old_text: &str, new_text: &str) -> (Vec<SpecDiffLine>, u32, u32) {
    let old_lines: Vec<&str> = if old_text.is_empty() {
        Vec::new()
    } else {
        old_text.lines().collect()
    };
    let new_lines: Vec<&str> = if new_text.is_empty() {
        Vec::new()
    } else {
        new_text.lines().collect()
    };

    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix + prefix < old_lines.len()
        && suffix + prefix < new_lines.len()
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let mut out = Vec::new();
    let (mut added, mut removed) = (0u32, 0u32);
    for (idx, line) in old_lines.iter().take(prefix).enumerate() {
        out.push(make_diff_line(
            SpecDiffLineKind::Context,
            line,
            Some(idx),
            Some(idx),
        ));
    }
    diff_middle(
        &old_lines[prefix..old_lines.len() - suffix],
        &new_lines[prefix..new_lines.len() - suffix],
        prefix,
        &mut out,
        &mut added,
        &mut removed,
    );
    let (old_tail, new_tail) = (old_lines.len() - suffix, new_lines.len() - suffix);
    for offset in 0..suffix {
        out.push(make_diff_line(
            SpecDiffLineKind::Context,
            old_lines[old_tail + offset],
            Some(old_tail + offset),
            Some(new_tail + offset),
        ));
    }
    (out, added, removed)
}

fn diff_middle(
    mid_old: &[&str],
    mid_new: &[&str],
    base: usize,
    out: &mut Vec<SpecDiffLine>,
    added: &mut u32,
    removed: &mut u32,
) {
    let (rows, cols) = (mid_old.len(), mid_new.len());
    if rows == 0 && cols == 0 {
        return;
    }
    if rows.saturating_mul(cols) > MAX_LCS_CELLS {
        for (i, line) in mid_old.iter().enumerate() {
            *removed += 1;
            out.push(make_diff_line(
                SpecDiffLineKind::Removed,
                line,
                Some(base + i),
                None,
            ));
        }
        for (j, line) in mid_new.iter().enumerate() {
            *added += 1;
            out.push(make_diff_line(
                SpecDiffLineKind::Added,
                line,
                None,
                Some(base + j),
            ));
        }
        return;
    }

    let stride = cols + 1;
    let mut dp = vec![0usize; (rows + 1) * stride];
    for i in (0..rows).rev() {
        for j in (0..cols).rev() {
            dp[i * stride + j] = if mid_old[i] == mid_new[j] {
                dp[(i + 1) * stride + (j + 1)] + 1
            } else {
                dp[(i + 1) * stride + j].max(dp[i * stride + (j + 1)])
            };
        }
    }

    let (mut i, mut j) = (0usize, 0usize);
    while i < rows && j < cols {
        if mid_old[i] == mid_new[j] {
            out.push(make_diff_line(
                SpecDiffLineKind::Context,
                mid_old[i],
                Some(base + i),
                Some(base + j),
            ));
            i += 1;
            j += 1;
        } else if dp[(i + 1) * stride + j] >= dp[i * stride + (j + 1)] {
            *removed += 1;
            out.push(make_diff_line(
                SpecDiffLineKind::Removed,
                mid_old[i],
                Some(base + i),
                None,
            ));
            i += 1;
        } else {
            *added += 1;
            out.push(make_diff_line(
                SpecDiffLineKind::Added,
                mid_new[j],
                None,
                Some(base + j),
            ));
            j += 1;
        }
    }
    while i < rows {
        *removed += 1;
        out.push(make_diff_line(
            SpecDiffLineKind::Removed,
            mid_old[i],
            Some(base + i),
            None,
        ));
        i += 1;
    }
    while j < cols {
        *added += 1;
        out.push(make_diff_line(
            SpecDiffLineKind::Added,
            mid_new[j],
            None,
            Some(base + j),
        ));
        j += 1;
    }
}

/// Computes a deterministic per-document line diff between two spec versions.
#[must_use]
pub fn compute_spec_version_diff(
    ver_a: u32,
    docs_a: &[SpecDocument],
    ver_b: u32,
    docs_b: &[SpecDocument],
) -> SpecVersionDiff {
    let map_a: BTreeMap<String, &str> = docs_a
        .iter()
        .map(|d| (normalize_spec_doc_path(&d.path), d.content.as_str()))
        .collect();
    let map_b: BTreeMap<String, &str> = docs_b
        .iter()
        .map(|d| (normalize_spec_doc_path(&d.path), d.content.as_str()))
        .collect();
    let all_paths: std::collections::BTreeSet<&str> = map_a
        .keys()
        .chain(map_b.keys())
        .map(String::as_str)
        .collect();

    let mut documents = Vec::new();
    let (mut total_added, mut total_removed) = (0u32, 0u32);

    for path in all_paths {
        let change = match (map_a.get(path).copied(), map_b.get(path).copied()) {
            (None, Some(b)) => Some((DiffFileStatus::Added, "", b)),
            (Some(a), None) => Some((DiffFileStatus::Deleted, a, "")),
            (Some(a), Some(b)) if a != b => Some((DiffFileStatus::Modified, a, b)),
            (Some(_), Some(_)) | (None, None) => None,
        };
        if let Some((status, old_body, new_body)) = change {
            let (lines, added_lines, removed_lines) = diff_lines(old_body, new_body);
            total_added += added_lines;
            total_removed += removed_lines;
            documents.push(SpecDocumentDiff {
                path: (*path).to_owned(),
                status,
                added_lines,
                removed_lines,
                lines,
            });
        }
    }

    SpecVersionDiff {
        from_version: ver_a,
        to_version: ver_b,
        documents,
        total_added_lines: total_added,
        total_removed_lines: total_removed,
    }
}

fn tally_cards(
    cards: &[SessionCard],
    agg: &mut SpecCardColumnCounts,
) -> (SpecCardColumnCounts, u32, u32, u32) {
    let mut counts = SpecCardColumnCounts::default();
    let (mut total, mut done, mut non_done) = (0u32, 0u32, 0u32);
    for card in cards {
        total += 1;
        match card.column {
            BoardColumn::Backlog => {
                counts.backlog += 1;
                agg.backlog += 1;
                non_done += 1;
            }
            BoardColumn::InProgress => {
                counts.in_progress += 1;
                agg.in_progress += 1;
                non_done += 1;
            }
            BoardColumn::ToTest => {
                counts.to_test += 1;
                agg.to_test += 1;
                non_done += 1;
            }
            BoardColumn::HumanReview => {
                counts.human_review += 1;
                agg.human_review += 1;
                non_done += 1;
            }
            BoardColumn::Done => {
                counts.done += 1;
                agg.done += 1;
                done += 1;
            }
            BoardColumn::Blocked => {
                counts.blocked += 1;
                agg.blocked += 1;
                non_done += 1;
            }
        }
    }
    (counts, total, done, non_done)
}

/// Aggregates linked sessions and card counts by column for a spec, setting `suggest_done`
/// iff at least one linked session exists, all linked sessions are `Completed`, and zero
/// non-`Done` cards remain.
#[must_use]
pub fn compute_spec_progress(
    spec_id: &SpecId,
    current_version: u32,
    sessions: &[Session],
    cards_by_session: &BTreeMap<SessionId, Vec<SessionCard>>,
) -> SpecProgressReport {
    let mut linked_sessions: Vec<SpecLinkedSessionSummary> = Vec::new();
    let mut agg_counts = SpecCardColumnCounts::default();
    let (mut agg_total, mut agg_done, mut agg_non_done) = (0u32, 0u32, 0u32);

    for session in sessions
        .iter()
        .filter(|s| s.spec_id.as_ref() == Some(spec_id))
    {
        let cards = cards_by_session
            .get(&session.id)
            .map_or(session.cards.as_slice(), Vec::as_slice);
        let (counts, total, done, non_done) = tally_cards(cards, &mut agg_counts);
        agg_total += total;
        agg_done += done;
        agg_non_done += non_done;
        linked_sessions.push(SpecLinkedSessionSummary {
            session_id: session.id.clone(),
            title: session.title.clone(),
            status: session.status,
            spec_version: session.spec_version,
            card_counts: counts,
            total_cards: total,
            done_cards: done,
            non_done_cards: non_done,
            updated_at_utc_ms: session.updated_at_utc_ms,
        });
    }

    linked_sessions.sort_by(|a, b| {
        b.updated_at_utc_ms
            .cmp(&a.updated_at_utc_ms)
            .then_with(|| a.session_id.as_str().cmp(b.session_id.as_str()))
    });
    let all_sessions_completed = !linked_sessions.is_empty()
        && linked_sessions
            .iter()
            .all(|s| s.status == SessionStatus::Completed);

    SpecProgressReport {
        spec_id: spec_id.clone(),
        current_version,
        linked_sessions,
        card_counts: agg_counts,
        total_cards: agg_total,
        done_cards: agg_done,
        non_done_cards: agg_non_done,
        all_sessions_completed,
        suggest_done: all_sessions_completed && agg_non_done == 0,
    }
}

/// Returns `true` when `author_name` represents a human user rather than an agent.
#[must_use]
pub fn is_manual_card_author(author_name: &str) -> bool {
    matches!(
        author_name.trim().to_ascii_lowercase().as_str(),
        "user" | "you" | "human"
    )
}

/// Returns `true` when `card` is an unstarted generated `Backlog` card that may be replaced.
#[must_use]
pub fn is_replaceable_generated_card(card: &SessionCard) -> bool {
    card.column == BoardColumn::Backlog
        && !is_manual_card_author(&card.author_name)
        && card.commits_count == 0
        && card.branch_name.is_none()
        && card.sent_back_count == 0
        && card.total_tokens == 0
        && !card.passed_qa_first_try
        && card.iteration <= 1
}

fn node_agent_id(kind: &NodeKind) -> Option<&flow_contracts::AgentId> {
    match kind {
        NodeKind::Agent { agent_id, .. } | NodeKind::Harness { agent_id, .. } => agent_id.as_ref(),
        NodeKind::Start {}
        | NodeKind::End {}
        | NodeKind::Input { .. }
        | NodeKind::Code { .. }
        | NodeKind::LoopController { .. }
        | NodeKind::Router { .. }
        | NodeKind::SubFlow { .. } => None,
    }
}

fn match_flow_turn<'a>(
    turn: &SessionTurn,
    flow: Option<&'a FlowGraph>,
    by_order: &HashMap<u32, &'a FlowTurnDef>,
    by_step: &HashMap<&'a str, &'a FlowTurnDef>,
) -> Option<&'a FlowTurnDef> {
    if let Some(graph) = flow {
        let agent_ids: HashSet<&str> = turn
            .agents
            .iter()
            .filter_map(|a| a.agent_id.as_ref().map(flow_contracts::AgentId::as_str))
            .collect();
        for node in &graph.nodes {
            if let Some(aid) = node_agent_id(&node.kind)
                && agent_ids.contains(aid.as_str())
                && let Some(step_id) = node.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref())
                && let Some(ft) = by_step.get(step_id.as_str())
            {
                return Some(*ft);
            }
        }
    }
    by_order.get(&turn.order_index).copied()
}

fn resolve_turn_output_kind(
    turn: &SessionTurn,
    matched_ft: Option<&FlowTurnDef>,
    flow: Option<&FlowGraph>,
    agents_by_id: &HashMap<&str, &AgentProfile>,
    agents_by_name: &HashMap<String, &AgentProfile>,
) -> Option<OutputKind> {
    let explicit = turn
        .output_spec
        .expected_kind
        .filter(|k| *k != OutputKind::Any);
    if explicit.is_some() {
        return explicit;
    }
    if let Some(kind) = matched_ft
        .and_then(|ft| ft.output_kind)
        .filter(|k| *k != OutputKind::Any)
    {
        return Some(kind);
    }
    for ta in &turn.agents {
        let profile = ta
            .agent_id
            .as_ref()
            .and_then(|id| agents_by_id.get(id.as_str()).copied())
            .or_else(|| {
                agents_by_name
                    .get(&ta.agent_name.trim().to_ascii_lowercase())
                    .copied()
            });
        if let Some(kind) = profile
            .map(|p| p.output_contract.kind())
            .filter(|k| *k != OutputKind::Any)
        {
            return Some(kind);
        }
    }
    if let (Some(graph), Some(ft)) = (flow, matched_ft) {
        for node in graph
            .nodes
            .iter()
            .filter(|n| n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(&ft.id))
        {
            let kind = match &node.kind {
                NodeKind::Agent {
                    agent_id,
                    required_output,
                    ..
                } => required_output
                    .filter(|k| *k != OutputKind::Any)
                    .or_else(|| {
                        agent_id
                            .as_ref()
                            .and_then(|id| agents_by_id.get(id.as_str()))
                            .map(|p| p.output_contract.kind())
                    }),
                NodeKind::Code { output_kind, .. } | NodeKind::SubFlow { output_kind, .. } => {
                    Some(*output_kind)
                }
                NodeKind::Harness { agent_id, .. } => agent_id
                    .as_ref()
                    .and_then(|id| agents_by_id.get(id.as_str()))
                    .and_then(|p| {
                        matches!(p.output_contract, OutputContract::Cards { .. })
                            .then_some(OutputKind::Cards)
                    }),
                NodeKind::Start {}
                | NodeKind::End {}
                | NodeKind::Input { .. }
                | NodeKind::LoopController { .. }
                | NodeKind::Router { .. } => None,
            };
            if let Some(k) = kind.filter(|k| *k != OutputKind::Any) {
                return Some(k);
            }
        }
    }
    turn.output_spec.expected_kind
}

/// Plans which turns to skip/reopen and which cards to preserve or replace during a spec
/// revision, driven strictly by declarative turn/output/agent contracts (no hardcoded names).
#[must_use]
pub fn plan_spec_revision(
    session: &Session,
    flow: Option<&FlowGraph>,
    agents: &[AgentProfile],
    target_turn_id: Option<&TurnId>,
    reset_cards: bool,
) -> SpecRevisionPlan {
    let agents_by_id: HashMap<&str, &AgentProfile> =
        agents.iter().map(|a| (a.id.as_str(), a)).collect();
    let agents_by_name: HashMap<String, &AgentProfile> = agents
        .iter()
        .map(|a| (a.name.trim().to_ascii_lowercase(), a))
        .collect();

    let flow_turns: &[FlowTurnDef] = flow
        .and_then(|g| g.ui_meta.as_ref())
        .map_or(&[], |ui| ui.turns.as_slice());
    let by_order: HashMap<u32, &FlowTurnDef> =
        flow_turns.iter().map(|ft| (ft.order_index, ft)).collect();
    let by_step: HashMap<&str, &FlowTurnDef> =
        flow_turns.iter().map(|ft| (ft.id.as_str(), ft)).collect();

    let mut ordered: Vec<&SessionTurn> = session.turns.iter().collect();
    ordered.sort_by_key(|t| t.order_index);

    let (mut skippable_turn_ids, mut cards_turn_ids) = (Vec::new(), Vec::new());
    let (mut first_opt, mut first_gated_text, mut first_text) = (None, None, None);

    for turn in &ordered {
        let matched_ft = match_flow_turn(turn, flow, &by_order, &by_step);
        let eff_kind =
            resolve_turn_output_kind(turn, matched_ft, flow, &agents_by_id, &agents_by_name);
        let is_opt = matched_ft.is_some_and(|ft| ft.optional == Some(true))
            || (matched_ft.is_none()
                && eff_kind == Some(OutputKind::Text)
                && turn.output_spec.requirement == TurnOutputRequirement::Optional);
        let is_gated = turn.human_gate || matched_ft.is_some_and(|ft| ft.gate.is_some());

        if is_opt {
            skippable_turn_ids.push(turn.id.clone());
            first_opt.get_or_insert_with(|| turn.id.clone());
        }
        if eff_kind == Some(OutputKind::Text) {
            if is_gated {
                first_gated_text.get_or_insert_with(|| turn.id.clone());
            }
            first_text.get_or_insert_with(|| turn.id.clone());
        }
        if eff_kind == Some(OutputKind::Cards) {
            cards_turn_ids.push(turn.id.clone());
        }
    }

    let explicit =
        target_turn_id.and_then(|tgt| ordered.iter().find(|t| &t.id == tgt).map(|t| t.id.clone()));
    let reset_turn_id = explicit
        .or(first_opt)
        .or(first_gated_text)
        .or(first_text)
        .or_else(|| cards_turn_ids.first().cloned());
    let reopened_turn_ids = reset_turn_id.as_ref().map_or_else(Vec::new, |tid| {
        let start = ordered
            .iter()
            .position(|t| &t.id == tid)
            .unwrap_or(ordered.len());
        ordered[start..].iter().map(|t| t.id.clone()).collect()
    });

    let (mut preserved_card_ids, mut replaceable_card_ids) = (Vec::new(), Vec::new());
    for card in &session.cards {
        if reset_cards && is_replaceable_generated_card(card) {
            replaceable_card_ids.push(card.id.clone());
        } else {
            preserved_card_ids.push(card.id.clone());
        }
    }

    SpecRevisionPlan {
        skippable_turn_ids,
        reset_turn_id,
        cards_turn_ids,
        reopened_turn_ids,
        preserved_card_ids,
        replaceable_card_ids,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU32;

    use flow_contracts::{
        AgentBackingKind, AgentId, AgentRuntimeConfig, CardSize, CommitAuthorMode, DeliveryPolicy,
        FlowGraphUiMeta, FlowId, FlowNode, FlowNodeUiMeta, GateKind, HarnessId, InvocationBudgets,
        NodeId, NodePosition, ProjectId, StepGateDef, StepId, TokenUsage, ToolPermissions,
        TurnAgentExecution, TurnOutputSpec, TurnStatus,
    };

    type TestResult = Result<(), String>;

    fn sample_agent(id: &str, name: &str, contract: OutputContract) -> AgentProfile {
        AgentProfile {
            id: AgentId::new(id),
            project_id: None,
            name: name.to_owned(),
            role: "Custom".to_owned(),
            avatar_cas_hash: None,
            runtime: AgentRuntimeConfig::CliHarness {
                provider: HarnessId::from("claude"),
                model: "sonnet".to_owned(),
                effort: None,
                system_prompt: String::new(),
                main_prompt: String::new(),
                tools: ToolPermissions {
                    read: true,
                    edit: false,
                    shell: false,
                    web: false,
                    library_item_ids: Vec::new(),
                },
                asset_worker: None,
            },
            output_contract: contract,
            budgets: InvocationBudgets {
                timeout_secs: NonZeroU32::new(60).unwrap_or(NonZeroU32::MIN),
                max_turns: None,
                max_consults: None,
            },
            ui_meta: Some(flow_contracts::AgentUiMetadata {
                backing_kind: Some(AgentBackingKind::ConfigFile),
                ..Default::default()
            }),
            created_at_utc_ms: 1_000,
            updated_at_utc_ms: 1_000,
            loop_guard: None,
            archived_at_utc_ms: None,
            deleted_at_utc_ms: None,
        }
    }

    fn sample_turn(
        session_id: &SessionId,
        id: &str,
        order_index: u32,
        title: &str,
        expected_kind: Option<OutputKind>,
        requirement: TurnOutputRequirement,
        agent_ids: Vec<(&str, &str)>,
    ) -> SessionTurn {
        SessionTurn {
            id: TurnId::new(id),
            session_id: session_id.clone(),
            order_index,
            round: 1,
            title: title.to_owned(),
            requires: String::new(),
            output_spec: TurnOutputSpec {
                requirement,
                expected_kind,
                description: String::new(),
            },
            human_gate: false,
            loop_label: None,
            status: TurnStatus::Done,
            started_at_utc_ms: None,
            ended_at_utc_ms: None,
            duration_ms: 0,
            tokens: TokenUsage::default(),
            agents: agent_ids
                .into_iter()
                .map(|(aid, name)| TurnAgentExecution {
                    agent_id: Some(AgentId::new(aid)),
                    agent_name: name.to_owned(),
                    agent_role: "Role".to_owned(),
                    model_label: "sonnet".to_owned(),
                    status: TurnStatus::Done,
                    duration_ms: 0,
                    tokens: TokenUsage::default(),
                    cached_tokens: 0,
                    note: None,
                    consult_targets: Vec::new(),
                    incomplete_metrics: false,
                    reported_tokens: None,
                    override_audit: None,
                    failure: None,
                })
                .collect(),
            outputs: Vec::new(),
            conversation: Vec::new(),
            activity: Vec::new(),
            step_id: None,
            stopped_by: None,
            spec_checks: None,
            spec_unchecked: None,
            card_progress: None,
            failure: None,
        }
    }

    fn sample_card(
        session_id: &SessionId,
        id: &str,
        column: BoardColumn,
        author_name: &str,
    ) -> SessionCard {
        SessionCard {
            owner_tag: None,
            column_entered_at_utc_ms: None,
            keep_unfinished_branch: None,
            taken_back_delivery_id: None,
            later: None,
            preselected: None,
            auto_approved: None,
            qa_passed: None,
            qa_not_passed_flag: None,
            id: CardId::new(id),
            session_id: session_id.clone(),
            code: id.to_owned(),
            title: id.to_owned(),
            brief: String::new(),
            acceptance_criteria: None,
            column,
            group_name: None,
            folder_id: None,
            group_id: None,
            tags: Vec::new(),
            depends_on_codes: Vec::new(),
            assigned_agent_name: None,
            author_name: author_name.to_owned(),
            round: 1,
            iteration: 1,
            max_iterations: 3,
            size: CardSize::M,
            branch_name: None,
            commits_count: 0,
            branch_gone: None,
            passed_qa_first_try: false,
            sent_back_count: 0,
            total_tokens: 0,
            updated_at_utc_ms: 1_000,
            stopped_by: None,
            conflict_retry_used: None,
            folder_commits: None,
            kind: None,
            related_card_ids: None,
            chosen_for_round: None,
            chat_draft: None,
            pending_chat_return: None,
            retest: None,
            asks_read_hash: None,
            asks_changed: None,
        }
    }

    fn sample_session(
        id: &str,
        spec_id: Option<&SpecId>,
        status: SessionStatus,
        turns: Vec<SessionTurn>,
        cards: Vec<SessionCard>,
        updated_at_utc_ms: i64,
    ) -> Session {
        Session {
            child_of: None,
            round_team: None,
            first_estimate: None,
            current_estimate: None,
            appetite: None,
            resolved_appetite: None,
            appetite_warned_at_utc_ms: None,
            repeat_state: None,
            stop: None,
            first_version_at_utc_ms: None,
            blocked_by: None,
            breakpoints: None,
            step_mode: None,
            trigger_attribution: None,
            after_restart: None,
            max_parallel_cards: None,
            yolo: None,
            launch_yolo: None,
            id: SessionId::new(id),
            project_id: Some(ProjectId::new("prj_1")),
            flow_id: Some(FlowId::from("flw_1")),
            project_name: "Project".to_owned(),
            title: format!("Session {id}"),
            brief: "Brief".to_owned(),
            status,
            yolo_enabled: false,
            delivered_round: 0,
            current_round: 1,
            delivery_policy: DeliveryPolicy::default(),
            commit_author_mode: CommitAuthorMode::default(),
            active_turn_id: None,
            linked_run_id: None,
            spec_id: spec_id.cloned(),
            spec_version: spec_id.map(|_| 1),
            skip_spec_turn: None,
            skip_optional_steps: None,
            folder_bindings: None,
            launch_snapshot: None,
            settings_snapshot: None,
            pause_reason: None,
            paused_at_utc_ms: None,
            work_stopped_at_utc_ms: None,
            finishing_runs_count: None,
            finished_by_user_at_utc_ms: None,
            guard_limits: None,
            turns,
            cards,
            timeline: Vec::new(),
            assets: Vec::new(),
            created_at_utc_ms: 1_000,
            updated_at_utc_ms,
            protected_documents: None,
            spec_unchecked: None,
            active_nodes: None,
            card_failures: None,
            check_offers: None,
            archived_at_utc_ms: None,
            deleted_at_utc_ms: None,
        }
    }

    #[test]
    fn validate_spec_documents_and_session_filename_mapping() -> TestResult {
        // Synthesizes product-spec.md when documents is None.
        let synth = validate_spec_documents(None, Some("# Overview\nBody"))
            .map_err(|e| format!("unexpected error: {e:?}"))?;
        assert_eq!(
            synth,
            vec![SpecDocument {
                path: "product-spec.md".to_owned(),
                content: "# Overview\nBody".to_owned(),
            }]
        );

        // Single-document spec maps deterministically to product-spec.md for sessions.
        let single_custom = validate_spec_documents(
            Some(&[SpecDocument {
                path: "./docs/requirements.markdown".to_owned(),
                content: "Req".to_owned(),
            }]),
            None,
        )
        .map_err(|e| format!("unexpected error: {e:?}"))?;
        assert_eq!(single_custom[0].path, "docs/requirements.markdown");
        let mapped_single = map_spec_documents_for_session(&single_custom);
        assert_eq!(mapped_single[0].path, "product-spec.md");
        assert_eq!(mapped_single[0].content, "Req");

        // Multi-document spec preserves normalized relative paths.
        let multi = validate_spec_documents(
            Some(&[
                SpecDocument {
                    path: "overview.md".to_owned(),
                    content: "# Main".to_owned(),
                },
                SpecDocument {
                    path: "notes/api.txt".to_owned(),
                    content: "Endpoints".to_owned(),
                },
            ]),
            None,
        )
        .map_err(|e| format!("unexpected error: {e:?}"))?;
        let mapped_multi = map_spec_documents_for_session(&multi);
        assert_eq!(mapped_multi.len(), 2);
        assert_eq!(mapped_multi[0].path, "overview.md");
        assert_eq!(mapped_multi[1].path, "notes/api.txt");

        // Rejects traversal, absolute path, unsupported extension, duplicate case-insensitively, and secret.
        let invalid = [
            SpecDocument {
                path: "../escape.md".to_owned(),
                content: "ok".to_owned(),
            },
            SpecDocument {
                path: "/abs/spec.md".to_owned(),
                content: "ok".to_owned(),
            },
            SpecDocument {
                path: "code/main.rs".to_owned(),
                content: "ok".to_owned(),
            },
            SpecDocument {
                path: "./docs/Spec.md".to_owned(),
                content: "ok".to_owned(),
            },
            SpecDocument {
                path: "docs/spec.MD".to_owned(),
                content: "Use sk-ant-api03-secretvalue1234567890abcdef".to_owned(),
            },
        ];
        let errs = match validate_spec_documents(Some(&invalid), None) {
            Ok(_) => return Err("expected invalid documents to fail".to_owned()),
            Err(errs) => errs,
        };
        assert!(errs.iter().any(|e| e.code == "invalid_relative_path"));
        assert!(errs.iter().any(|e| e.code == "unsupported_extension"));
        assert!(errs.iter().any(|e| e.code == "duplicate_path"));
        assert!(errs.iter().any(|e| e.code == "forbidden_secret"));
        Ok(())
    }

    #[test]
    fn compute_spec_version_diff_tracks_added_modified_and_deleted_docs() {
        let docs_a = vec![
            SpecDocument {
                path: "same.md".to_owned(),
                content: "unchanged\n".to_owned(),
            },
            SpecDocument {
                path: "main.md".to_owned(),
                content: "line 1\nold line\nline 3".to_owned(),
            },
            SpecDocument {
                path: "legacy.txt".to_owned(),
                content: "remove me".to_owned(),
            },
        ];
        let docs_b = vec![
            SpecDocument {
                path: "same.md".to_owned(),
                content: "unchanged\n".to_owned(),
            },
            SpecDocument {
                path: "main.md".to_owned(),
                content: "line 1\nnew line\nline 3".to_owned(),
            },
            SpecDocument {
                path: "extra.md".to_owned(),
                content: "added line 1\nadded line 2".to_owned(),
            },
        ];

        let diff = compute_spec_version_diff(1, &docs_a, 2, &docs_b);
        assert_eq!(diff.from_version, 1);
        assert_eq!(diff.to_version, 2);
        assert_eq!(diff.documents.len(), 3);
        assert_eq!(diff.documents[0].path, "extra.md");
        assert_eq!(diff.documents[0].status, DiffFileStatus::Added);
        assert_eq!(diff.documents[0].added_lines, 2);
        assert_eq!(diff.documents[1].path, "legacy.txt");
        assert_eq!(diff.documents[1].status, DiffFileStatus::Deleted);
        assert_eq!(diff.documents[1].removed_lines, 1);
        assert_eq!(diff.documents[2].path, "main.md");
        assert_eq!(diff.documents[2].status, DiffFileStatus::Modified);
        assert_eq!(diff.documents[2].added_lines, 1);
        assert_eq!(diff.documents[2].removed_lines, 1);
        assert_eq!(diff.total_added_lines, 3);
        assert_eq!(diff.total_removed_lines, 2);
    }

    #[test]
    fn compute_spec_progress_suggests_done_only_when_all_completed_and_zero_non_done_cards() {
        let spec_id = SpecId::new("spc_alpha");
        let other_spec = SpecId::new("spc_other");

        // 0 linked sessions -> suggest_done = false.
        let unlinked = sample_session(
            "ses_other",
            Some(&other_spec),
            SessionStatus::Completed,
            Vec::new(),
            Vec::new(),
            100,
        );
        let empty_report = compute_spec_progress(
            &spec_id,
            2,
            std::slice::from_ref(&unlinked),
            &BTreeMap::new(),
        );
        assert!(empty_report.linked_sessions.is_empty());
        assert!(!empty_report.all_sessions_completed);
        assert!(!empty_report.suggest_done);

        // 2 linked sessions, both Completed, but 1 card in HumanReview -> suggest_done = false.
        let s1 = sample_session(
            "ses_1",
            Some(&spec_id),
            SessionStatus::Completed,
            Vec::new(),
            Vec::new(),
            200,
        );
        let s2 = sample_session(
            "ses_2",
            Some(&spec_id),
            SessionStatus::Completed,
            Vec::new(),
            Vec::new(),
            300,
        );
        let mut cards_map = BTreeMap::new();
        cards_map.insert(
            s1.id.clone(),
            vec![sample_card(&s1.id, "C-1", BoardColumn::Done, "Dev")],
        );
        cards_map.insert(
            s2.id.clone(),
            vec![sample_card(&s2.id, "C-2", BoardColumn::HumanReview, "QA")],
        );
        let pending_cards = compute_spec_progress(
            &spec_id,
            2,
            &[unlinked.clone(), s1.clone(), s2.clone()],
            &cards_map,
        );
        assert_eq!(pending_cards.linked_sessions.len(), 2);
        assert!(pending_cards.all_sessions_completed);
        assert_eq!(pending_cards.done_cards, 1);
        assert_eq!(pending_cards.non_done_cards, 1);
        assert_eq!(pending_cards.card_counts.human_review, 1);
        assert!(!pending_cards.suggest_done);

        // One session Running even when all cards Done -> suggest_done = false.
        let s2_running = sample_session(
            "ses_2",
            Some(&spec_id),
            SessionStatus::Running,
            Vec::new(),
            Vec::new(),
            300,
        );
        cards_map.insert(
            s2.id.clone(),
            vec![sample_card(&s2.id, "C-2", BoardColumn::Done, "QA")],
        );
        let active_session =
            compute_spec_progress(&spec_id, 2, &[s1.clone(), s2_running], &cards_map);
        assert!(!active_session.all_sessions_completed);
        assert!(!active_session.suggest_done);

        // All linked sessions Completed AND all cards Done -> suggest_done = true.
        let ready = compute_spec_progress(&spec_id, 2, &[unlinked, s1, s2], &cards_map);
        assert!(ready.all_sessions_completed);
        assert_eq!(ready.total_cards, 2);
        assert_eq!(ready.done_cards, 2);
        assert_eq!(ready.non_done_cards, 0);
        assert!(ready.suggest_done);
    }

    #[test]
    fn plan_spec_revision_uses_contracts_only_and_preserves_manual_and_started_cards() {
        // Deliberately use arbitrary non-"Spec"/non-"PM" names to enforce HC1.
        let sid = SessionId::new("ses_rev");
        let mut t_alpha = sample_turn(
            &sid,
            "trn_alpha",
            1,
            "Phase Alpha",
            Some(OutputKind::Text),
            TurnOutputRequirement::Optional,
            vec![("agt_alpha", "AuthoringBot")],
        );
        t_alpha.human_gate = true;
        let t_beta = sample_turn(
            &sid,
            "trn_beta",
            2,
            "Phase Beta",
            None,
            TurnOutputRequirement::Required,
            vec![("agt_beta", "OrganizerBot")],
        );
        let t_gamma = sample_turn(
            &sid,
            "trn_gamma",
            3,
            "Phase Gamma",
            Some(OutputKind::Code),
            TurnOutputRequirement::Required,
            vec![("agt_gamma", "BuilderBot")],
        );

        let flow = FlowGraph {
            id: FlowId::from("flw_custom"),
            name: "Custom Flow".to_owned(),
            description: String::new(),
            nodes: vec![
                FlowNode {
                    id: NodeId::from("n_alpha"),
                    label: "Alpha Node".to_owned(),
                    position: NodePosition::default(),
                    kind: NodeKind::Agent {
                        agent_id: Some(AgentId::new("agt_alpha")),
                        overrides: None,
                        output_globs: Vec::new(),
                        required_output: None,
                    },
                    inputs: Vec::new(),
                    outputs: Vec::new(),
                    ui_meta: Some(FlowNodeUiMeta {
                        turn_id: Some(StepId::new("step_1")),
                        ..Default::default()
                    }),
                },
                FlowNode {
                    id: NodeId::from("n_beta"),
                    label: "Beta Node".to_owned(),
                    position: NodePosition::default(),
                    kind: NodeKind::Agent {
                        agent_id: Some(AgentId::new("agt_beta")),
                        overrides: None,
                        output_globs: Vec::new(),
                        required_output: None,
                    },
                    inputs: Vec::new(),
                    outputs: Vec::new(),
                    ui_meta: Some(FlowNodeUiMeta {
                        turn_id: Some(StepId::new("step_2")),
                        ..Default::default()
                    }),
                },
            ],
            edges: Vec::new(),
            ui_meta: Some(FlowGraphUiMeta {
                turns: vec![
                    FlowTurnDef {
                        wait_for_me: None,
                        segment: None,
                        after_cadence: None,
                        inputs: None,
                        allow_subflow: None,
                        allow_off_round_consults: None,
                        question_policy: None,
                        id: StepId::new("step_1"),
                        order_index: 1,
                        title: "Phase Alpha".to_owned(),
                        description: String::new(),
                        output_name: Some("requirements".to_owned()),
                        output_kind: Some(OutputKind::Text),
                        conversation_turns: None,
                        gate: Some(StepGateDef {
                            kind: GateKind::ApproveOutput,
                            prompt: None,
                        }),
                        requires: None,
                        app_tools: None,
                        optional: Some(true),
                        parallel_fan_out: None,
                        conversations_allowed: None,
                        skippable_when: None,
                        step_mode: None,
                        prerequisite_outputs: None,
                        max_parallel_cards: None,
                        check_by: None,
                        max_check_retries: None,
                        protected_documents: None,
                        forbid_protected_doc_edits: None,
                    },
                    FlowTurnDef {
                        wait_for_me: None,
                        segment: None,
                        after_cadence: None,
                        inputs: None,
                        allow_subflow: None,
                        allow_off_round_consults: None,
                        question_policy: None,
                        id: StepId::new("step_2"),
                        order_index: 2,
                        title: "Phase Beta".to_owned(),
                        description: String::new(),
                        output_name: Some("work_items".to_owned()),
                        output_kind: None,
                        conversation_turns: None,
                        gate: None,
                        requires: None,
                        app_tools: None,
                        optional: None,
                        parallel_fan_out: None,
                        conversations_allowed: None,
                        skippable_when: None,
                        step_mode: None,
                        prerequisite_outputs: None,
                        max_parallel_cards: None,
                        check_by: None,
                        max_check_retries: None,
                        protected_documents: None,
                        forbid_protected_doc_edits: None,
                    },
                ],
                ..Default::default()
            }),
        };

        let agents = vec![
            sample_agent(
                "agt_alpha",
                "AuthoringBot",
                OutputContract::Text {
                    expected_files: vec![],
                },
            ),
            sample_agent(
                "agt_beta",
                "OrganizerBot",
                OutputContract::Cards {
                    placeholder_note: None,
                },
            ),
            sample_agent(
                "agt_gamma",
                "BuilderBot",
                OutputContract::Code {
                    check_command: None,
                },
            ),
        ];

        let mut started_backlog = sample_card(
            &sid,
            "crd_started_backlog",
            BoardColumn::Backlog,
            "OrganizerBot",
        );
        started_backlog.commits_count = 1;

        let cards = vec![
            sample_card(
                &sid,
                "crd_gen_backlog",
                BoardColumn::Backlog,
                "OrganizerBot",
            ),
            sample_card(&sid, "crd_manual_backlog", BoardColumn::Backlog, "User"),
            sample_card(&sid, "crd_you_backlog", BoardColumn::Backlog, "You"),
            sample_card(
                &sid,
                "crd_in_progress",
                BoardColumn::InProgress,
                "OrganizerBot",
            ),
            sample_card(&sid, "crd_done", BoardColumn::Done, "OrganizerBot"),
            started_backlog,
        ];

        let session = sample_session(
            "ses_rev",
            None,
            SessionStatus::Completed,
            vec![t_alpha.clone(), t_beta.clone(), t_gamma.clone()],
            cards,
            2_000,
        );

        let plan = plan_spec_revision(&session, Some(&flow), &agents, None, true);
        assert_eq!(plan.skippable_turn_ids, vec![t_alpha.id.clone()]);
        assert_eq!(plan.cards_turn_ids, vec![t_beta.id.clone()]);
        assert_eq!(plan.reset_turn_id, Some(t_alpha.id.clone()));
        assert_eq!(
            plan.reopened_turn_ids,
            vec![t_alpha.id, t_beta.id.clone(), t_gamma.id.clone()]
        );
        assert_eq!(
            plan.replaceable_card_ids,
            vec![CardId::new("crd_gen_backlog")]
        );
        assert_eq!(
            plan.preserved_card_ids,
            vec![
                CardId::new("crd_manual_backlog"),
                CardId::new("crd_you_backlog"),
                CardId::new("crd_in_progress"),
                CardId::new("crd_done"),
                CardId::new("crd_started_backlog"),
            ]
        );

        // Explicit target_turn_id (e.g. jump straight to Cards turn) reopens from there onward.
        let cards_only_plan =
            plan_spec_revision(&session, Some(&flow), &agents, Some(&t_beta.id), false);
        assert_eq!(cards_only_plan.reset_turn_id, Some(t_beta.id.clone()));
        assert_eq!(
            cards_only_plan.reopened_turn_ids,
            vec![t_beta.id, t_gamma.id]
        );
        assert!(cards_only_plan.replaceable_card_ids.is_empty());
        assert_eq!(cards_only_plan.preserved_card_ids.len(), 6);
    }
}
