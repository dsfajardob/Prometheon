//! Pure rules of a round's integration (HC1, HC7, zero I/O, no clock): finding the
//! integration step from the graph's shape, deciding when a round's cards have settled so
//! integration is due, classifying how the integration loop ended, reading follow-up cards from
//! a JSON or text verdict, and building the round's Integration, Regression and FollowUp cards.

use flow_contracts::{
    BoardColumn, CardId, CardKind, CardSize, FlowGraph, FlowTurnDef, FlowValue, NodeId,
    SessionCard, SessionId, StepId, StepMode, StepSegment,
};
use serde_json::Value;

use super::{
    card_loop::{CardLoop, LoopOutcome, card_loop},
    state::{EngineCard, SessionState, UnitPhase},
};

/// Maximum number of follow-up cards kept from a single integration verdict.
pub const MAX_FOLLOW_UPS: usize = 10;
/// Maximum Unicode characters kept for a follow-up card's `folder_id`.
pub const MAX_FOLDER_ID_CHARS: usize = 160;
/// Maximum Unicode characters kept for a follow-up card title.
pub const MAX_TITLE_CHARS: usize = 160;
/// Maximum Unicode characters kept for the verifier's last finding.
pub const MAX_FINDING_CHARS: usize = 600;
/// Maximum Unicode characters kept for a card brief written by integration rules.
pub const MAX_BRIEF_CHARS: usize = 2_000;
/// Maximum trailing UTF-8 byte window scanned when looking for a JSON `follow_ups` object in a
/// text verdict (256 KiB).
pub const MAX_FOLLOW_UP_SCAN_BYTES: usize = 256 * 1024;
/// Maximum number of JSON object candidate starts tried (from the end of the text backwards)
/// when searching a text verdict for a `follow_ups` array.
pub const MAX_FOLLOW_UP_CANDIDATES: usize = 64;

/// The round's integration step, found by its shape in the flow graph: the first non-per-card
/// step after the per-card line whose loop has at least one checker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrationStep {
    pub step_id: StepId,
    pub loop_node: NodeId,
    pub max_iterations: u32,
    /// The loop's checkers, in graph order.
    pub verifiers: Vec<NodeId>,
    /// The loop's writers (other non-gate agent members of the step), in graph order.
    pub fixers: Vec<NodeId>,
}

/// How an integration loop ended, once its run finished.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IntegrationEnd {
    /// The verifier approved and nothing changed on disk.
    Clean,
    /// The verifier approved after fixers changed code; a person reviews the fix diff.
    FixesToReview,
    /// The loop ended without approval (round limit, break or no verifier answer).
    NotFixed { finding: Option<String> },
}

/// One follow-up card proposed by an integration verifier's JSON verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FollowUp {
    pub title: String,
    pub brief: String,
    pub folder_id: Option<String>,
}

fn is_per_card(step: &FlowTurnDef) -> bool {
    step.step_mode == Some(StepMode::PerCardLoop)
}

/// The first step after the per-card line that is not per-card and whose loop has at least one
/// checker (`card_loop(graph, &step.id)` with `checkers` non-empty). Its checkers are the
/// verifiers and its writers the fixers; `None` when the flow has none. A whole review (a
/// `Verdict` step without a loop) is not one, nor is a step marked before or after the rounds.
#[must_use]
pub fn integration_step(graph: &FlowGraph, steps: &[FlowTurnDef]) -> Option<IntegrationStep> {
    let mut ordered: Vec<&FlowTurnDef> = steps.iter().collect();
    ordered.sort_by_key(|s| s.order_index);
    ordered
        .into_iter()
        .skip_while(|s| !is_per_card(s))
        .skip_while(|s| is_per_card(s))
        .filter(|s| !is_per_card(s) && s.effective_segment() == StepSegment::Main)
        .find_map(|step| {
            let CardLoop {
                loop_node,
                max_iterations,
                checkers,
                writers,
            } = card_loop(graph, &step.id)?;
            (!checkers.is_empty()).then_some(IntegrationStep {
                step_id: step.id.clone(),
                loop_node,
                max_iterations,
                verifiers: checkers,
                fixers: writers,
            })
        })
}

const fn counts_for_integration(kind: CardKind) -> bool {
    match kind {
        CardKind::Work | CardKind::Regression | CardKind::ConflictFix | CardKind::FollowUp => true,
        CardKind::Integration => false,
    }
}

fn is_settled(state: &SessionState, card: &EngineCard) -> bool {
    match card.column {
        BoardColumn::Done => true,
        BoardColumn::Blocked => state.blocked_out(card),
        BoardColumn::Backlog => {
            state.returned.contains(&card.id)
                || state.sent_back(&card.id, u32::MAX)
                || state.deferred(card)
        }
        BoardColumn::InProgress | BoardColumn::ToTest | BoardColumn::HumanReview => false,
    }
}

pub(super) fn done_in_round(state: &SessionState, card_id: &CardId) -> bool {
    state.units.iter().any(|((_, cid), unit)| {
        cid.as_ref() == Some(card_id)
            && unit.round == state.round
            && unit.phase == UnitPhase::Succeeded
    })
}

/// Whether every selected work, regression, conflict-fix or follow-up card of the current round
/// is settled (`Done`, `Blocked` with no pending retry, or back in the `Backlog` because it was
/// returned, sent back or deferred).
#[must_use]
pub fn all_settled(state: &SessionState) -> bool {
    state.round > 0
        && state
            .cards
            .iter()
            .filter(|c| c.selected && counts_for_integration(c.kind))
            .all(|c| is_settled(state, c))
}

/// `Some(related)` once every card selected for the current round is settled (`Done`, `Blocked`
/// with no pending retry, or back in the `Backlog` because it was returned, sent back or
/// deferred) and at least one went `Done` in this round; `related` are the ids of those `Done`
/// cards, in board order. A card of kind `Integration` is never counted; a `FollowUp` card is
/// counted only once the user selects it.
#[must_use]
pub fn integration_due(state: &SessionState) -> Option<Vec<CardId>> {
    if state.round == 0 {
        return None;
    }
    let mut related = Vec::new();
    for card in &state.cards {
        if !card.selected || !counts_for_integration(card.kind) {
            continue;
        }
        if !is_settled(state, card) {
            return None;
        }
        if card.column == BoardColumn::Done && done_in_round(state, &card.id) {
            related.push(card.id.clone());
        }
    }
    (!related.is_empty()).then_some(related)
}

/// Classifies how the integration loop ended: `Clean` when approved with no changes,
/// `FixesToReview` when approved with changes, or `NotFixed { finding }` when it ended without
/// approval, carrying the verifier's last finding clipped safely at a UTF-8 boundary.
#[must_use]
pub fn integration_end(
    outcome: &LoopOutcome,
    changed: bool,
    last_verdict: Option<&FlowValue>,
) -> IntegrationEnd {
    match outcome {
        LoopOutcome::Approved { .. } if !changed => IntegrationEnd::Clean,
        LoopOutcome::Approved { .. } => IntegrationEnd::FixesToReview,
        LoopOutcome::NotPassed { .. } | LoopOutcome::NoChecker => IntegrationEnd::NotFixed {
            finding: last_verdict.and_then(verdict_finding),
        },
    }
}

/// Reads an optional `follow_ups` array of `{ title, brief, folder_id? }` from a verdict:
/// either a JSON object verdict (`summary`, `reason` and `finding` keep their meaning) or a
/// text verdict carrying a trailing or fenced JSON object (taking the last JSON object in the
/// trailing [`MAX_FOLLOW_UP_SCAN_BYTES`] — 256 KiB — that parses within at most
/// [`MAX_FOLLOW_UP_CANDIDATES`] — 64 — `{` object-start candidates from the end backwards and
/// has a `follow_ups` array). Drops entries without a non-blank title, clips title and brief,
/// and keeps at most [`MAX_FOLLOW_UPS`]. Anything else gives none and is never an error.
#[must_use]
pub fn follow_ups(verdict: &FlowValue) -> Vec<FollowUp> {
    match verdict {
        FlowValue::Json(Value::Object(map)) => map
            .get("follow_ups")
            .and_then(Value::as_array)
            .map_or_default(|entries| parse_follow_up_entries(entries)),
        FlowValue::Text(text) => text_follow_up_object(text)
            .map_or_default(|(_, entries)| parse_follow_up_entries(&entries)),
        FlowValue::Json(
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_),
        )
        | FlowValue::Asset(_)
        | FlowValue::Workspace(_)
        | FlowValue::Skip => Vec::new(),
    }
}

fn parse_follow_up_entries(entries: &[Value]) -> Vec<FollowUp> {
    entries
        .iter()
        .filter_map(|entry| {
            let obj = entry.as_object()?;
            let title = obj
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            let brief = obj
                .get("brief")
                .and_then(Value::as_str)
                .map_or("", str::trim);
            let folder_id = obj
                .get("folder_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.chars().count() <= MAX_FOLDER_ID_CHARS)
                .map(str::to_owned);
            Some(FollowUp {
                title: clip_chars(title, MAX_TITLE_CHARS),
                brief: clip_chars(brief, MAX_BRIEF_CHARS),
                folder_id,
            })
        })
        .take(MAX_FOLLOW_UPS)
        .collect()
}

fn tail_within(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let start = text.len() - max_bytes;
    let boundary = (start..=text.len())
        .find(|&i| text.is_char_boundary(i))
        .unwrap_or(text.len());
    text.get(boundary..).unwrap_or("")
}

fn is_json_object_start(slice: &str) -> bool {
    let rest = slice
        .strip_prefix('{')
        .map(|s| s.trim_start_matches([' ', '\t', '\r', '\n']));
    matches!(rest, Some(s) if s.starts_with('"'))
}

/// A text verdict's follow-ups object: the byte where it starts in `text`, and its entries.
fn text_follow_up_object(text: &str) -> Option<(usize, Vec<Value>)> {
    let tail = tail_within(text, MAX_FOLLOW_UP_SCAN_BYTES);
    let offset = text.len() - tail.len();
    let last_key = tail.rfind("\"follow_ups\"")?;
    let mut tried = 0usize;
    for (pos, _) in tail.get(..last_key)?.rmatch_indices('{') {
        let candidate = tail.get(pos..)?;
        if !is_json_object_start(candidate) {
            continue;
        }
        if tried >= MAX_FOLLOW_UP_CANDIDATES {
            break;
        }
        tried += 1;
        let mut stream = serde_json::Deserializer::from_str(candidate).into_iter::<Value>();
        if let Some(Ok(Value::Object(mut map))) = stream.next()
            && let Some(Value::Array(entries)) = map.remove("follow_ups")
        {
            return Some((offset + pos, entries));
        }
    }
    None
}

/// Whether an existing session card suppresses adding a follow-up with the same title and
/// folder on Integration card `source_id`: a `FollowUp` card of the session that is not `Done`,
/// or one already linked to `source_id`.
#[must_use]
pub fn follow_up_blocks_duplicate(card: &SessionCard, source_id: &CardId) -> bool {
    card.kind == Some(CardKind::FollowUp)
        && (card.column != BoardColumn::Done
            || card
                .related_card_ids
                .as_ref()
                .is_some_and(|ids| ids.contains(source_id)))
}

fn blank_card(
    session_id: SessionId,
    code: String,
    kind: CardKind,
    column: BoardColumn,
    now: i64,
) -> SessionCard {
    SessionCard {
        id: CardId::generate(),
        session_id,
        code,
        title: String::new(),
        brief: String::new(),
        acceptance_criteria: None,
        column,
        group_name: None,
        folder_id: None,
        group_id: None,
        tags: Vec::new(),
        depends_on_codes: Vec::new(),
        assigned_agent_name: None,
        author_name: "Prometheon".to_owned(),
        round: 0,
        iteration: 1,
        max_iterations: 1,
        size: CardSize::default(),
        branch_name: None,
        commits_count: 0,
        branch_gone: None,
        passed_qa_first_try: false,
        sent_back_count: 0,
        auto_approved: None,
        qa_passed: None,
        qa_not_passed_flag: None,
        total_tokens: 0,
        updated_at_utc_ms: now,
        stopped_by: None,
        keep_unfinished_branch: None,
        taken_back_delivery_id: None,
        later: None,
        preselected: None,
        owner_tag: None,
        column_entered_at_utc_ms: None,
        conflict_retry_used: None,
        folder_commits: None,
        kind: Some(kind),
        related_card_ids: None,
        chosen_for_round: None,
        chat_draft: None,
        pending_chat_return: None,
        retest: None,
        asks_read_hash: None,
        asks_changed: None,
    }
}

/// Builds the round's Integration card: kind `Integration`, titled `"Integration, round N"`,
/// `InProgress`, round `N`, with `related_card_ids` and round limit `limit`.
#[must_use]
pub fn integration_card(
    session_id: SessionId,
    round: u32,
    code: String,
    related: Vec<CardId>,
    limit: u32,
    now: i64,
) -> SessionCard {
    let mut card = blank_card(
        session_id,
        code,
        CardKind::Integration,
        BoardColumn::InProgress,
        now,
    );
    card.title = format!("Integration, round {round}");
    card.brief = format!("Verify and integrate the approved work of round {round}.");
    card.round = round;
    card.max_iterations = limit.max(1);
    card.related_card_ids = (!related.is_empty()).then_some(related);
    card
}

/// Turns an Integration card that was not fixed into a preselected `Backlog` `Regression` card,
/// appending the verifier's last finding (clipped) as a plain sentence to its brief while
/// keeping its branch name, commits and tokens.
#[must_use]
pub fn regression_of(card: &SessionCard, finding: Option<&str>) -> SessionCard {
    let note = match finding.map(str::trim).filter(|s| !s.is_empty()) {
        Some(text) => format!(
            "Integration did not pass. Last finding: {}",
            clip_chars(text, MAX_FINDING_CHARS)
        ),
        None => "Integration ended without approval.".to_owned(),
    };
    SessionCard {
        kind: Some(CardKind::Regression),
        preselected: Some(true),
        column: BoardColumn::Backlog,
        brief: append_brief(&card.brief, &note),
        pending_chat_return: None,
        retest: None,
        // A card of its own: no run has read what it asks yet.
        asks_read_hash: None,
        ..card.clone()
    }
}

/// Builds a `Backlog` `FollowUp` card related to `source` (the round's Integration card),
/// placed in `draft.folder_id` when given or `source.folder_id` otherwise.
#[must_use]
pub fn follow_up_card(
    source: &SessionCard,
    code: String,
    draft: &FollowUp,
    now: i64,
) -> SessionCard {
    let mut card = blank_card(
        source.session_id.clone(),
        code,
        CardKind::FollowUp,
        BoardColumn::Backlog,
        now,
    );
    card.title = clip_chars(draft.title.trim(), MAX_TITLE_CHARS);
    card.brief = clip_chars(draft.brief.trim(), MAX_BRIEF_CHARS);
    card.round = source.round;
    card.max_iterations = source.max_iterations.max(1);
    card.folder_id = draft
        .folder_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| source.folder_id.clone());
    card.related_card_ids = Some(vec![source.id.clone()]);
    card
}

/// A text verdict without its follow-ups object and the code fence that opens it: the finding
/// handed to the developers is the checker's prose, never the list of later work.
fn prose_before_follow_ups(text: &str) -> &str {
    let Some((start, _)) = text_follow_up_object(text) else {
        return text.trim();
    };
    let prose = text.get(..start).unwrap_or(text).trim();
    match prose.rsplit_once('\n') {
        Some((before, last)) if last.trim_start().starts_with("```") => before.trim(),
        None if prose.starts_with("```") => "",
        Some(_) | None => prose,
    }
}

fn verdict_finding(value: &FlowValue) -> Option<String> {
    let raw = match value {
        FlowValue::Text(text) => prose_before_follow_ups(text),
        FlowValue::Json(Value::Object(map)) => {
            ["summary", "reason", "finding"].into_iter().find_map(|k| {
                let text = map.get(k).and_then(Value::as_str).map(str::trim);
                text.filter(|s| !s.is_empty())
            })?
        }
        FlowValue::Json(Value::String(text)) => text.trim(),
        FlowValue::Json(Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_))
        | FlowValue::Asset(_)
        | FlowValue::Workspace(_)
        | FlowValue::Skip => return None,
    };
    if raw.is_empty() {
        return None;
    }
    let stripped = raw
        .strip_prefix("rejected")
        .or_else(|| raw.strip_prefix("Rejected"))
        .or_else(|| raw.strip_prefix("REJECTED"))
        .map(|rest| {
            rest.trim_start_matches([':', '-', '.', ' ', '\t', '\r', '\n'])
                .trim()
        });
    let body = match stripped {
        Some(rest) if !rest.is_empty() => rest,
        Some(_) | None => raw,
    };
    Some(clip_chars(body, MAX_FINDING_CHARS))
}

fn clip_chars(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((end, _)) => format!("{}…", text.get(..end).unwrap_or(text)),
        None => text.to_owned(),
    }
}

fn append_brief(existing: &str, note: &str) -> String {
    let base = existing.trim_end();
    if base.trim().is_empty() {
        return clip_chars(note, MAX_BRIEF_CHARS);
    }
    let note_len = note.chars().count();
    let sep = "\n\n";
    let room = MAX_BRIEF_CHARS.saturating_sub(note_len.saturating_add(sep.len()));
    if room == 0 {
        return clip_chars(note, MAX_BRIEF_CHARS);
    }
    let head = if base.chars().count() > room {
        clip_chars(base, room.saturating_sub(1))
    } else {
        base.to_owned()
    };
    format!("{head}{sep}{note}")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use flow_contracts::{
        BreakReason, CardFolderCommits, FlowConfigFile, FlowEngineBackend as _, QuotaStatus,
    };
    use serde_json::json;

    use super::super::decide::tests::{Res, card, key, pass, run, sess, turn};
    use super::super::state::EngineEvent;
    use super::*;
    use crate::disabled_effects::bypass_disabled_nodes;
    use crate::output_checks::{answer_approval, answer_verdict, verdict_approval};

    /// The Standard product team's earlier shape, with a round Integration step (the shipped team
    /// lands each approved card and has none).
    fn team() -> Res<FlowGraph> {
        let text = include_str!("../../../../tests/fixtures/flows/standard-team-v8.json");
        let cfg: FlowConfigFile = serde_json::from_str(text).map_err(|e| e.to_string())?;
        crate::TurnRoundFlowEngine
            .compile_config_to_graph(&cfg)
            .map_err(|e| format!("{e:?}"))
    }

    fn steps(graph: &FlowGraph) -> Vec<FlowTurnDef> {
        graph.ui_meta.iter().flat_map(|m| m.turns.clone()).collect()
    }

    #[test]
    fn integration_step_finds_the_first_checked_loop_after_the_per_card_line() -> Res<()> {
        let graph = team()?;
        let mut all = steps(&graph);
        all.reverse();
        let found = integration_step(&graph, &all).ok_or("expected integration step")?;
        assert_eq!(
            found,
            IntegrationStep {
                step_id: StepId::from("turn_5_ship"),
                loop_node: NodeId::from("int-loop"),
                max_iterations: 3,
                verifiers: vec![NodeId::from("agent-qa-int")],
                fixers: vec![
                    NodeId::from("agent-backend-int"),
                    NodeId::from("agent-frontend-int"),
                ],
            }
        );

        // Disabling the loop's checker leaves no verifier: no integration step.
        let no_checker =
            bypass_disabled_nodes(&graph, &BTreeSet::from([NodeId::from("agent-qa-int")]));
        assert_eq!(integration_step(&no_checker, &all), None);

        // A whole review (Verdict step without a loop) after the per-card line is not one.
        let mut review_only = steps(&graph);
        review_only.retain(|s| s.id.as_str() != "turn_5_ship");
        let whole_review: FlowTurnDef = serde_json::from_value(json!({
            "id": "turn_whole_review", "order_index": 5, "title": "Review",
            "description": "", "output_kind": "Verdict"
        }))
        .map_err(|e| e.to_string())?;
        review_only.push(whole_review);
        assert_eq!(integration_step(&graph, &review_only), None);

        // No per-card step -> None, even when a standard step has a checked loop.
        let no_per_card: Vec<FlowTurnDef> = steps(&graph)
            .into_iter()
            .filter(|s| s.step_mode != Some(StepMode::PerCardLoop))
            .collect();
        assert_eq!(integration_step(&graph, &no_per_card), None);

        // A checked loop before the per-card line is ignored.
        let mut before_only = steps(&graph);
        for s in &mut before_only {
            if s.id.as_str() == "turn_5_ship" {
                s.order_index = 0;
            }
        }
        assert_eq!(integration_step(&graph, &before_only), None);
        Ok(())
    }

    /// A step marked before or after the rounds is never the integration step, whatever its
    /// loop; marked main it is, as unmarked.
    #[test]
    fn a_marked_step_with_a_checked_loop_is_not_integration() -> Res<()> {
        let graph = team()?;
        for (segment, found) in [
            (StepSegment::Main, true),
            (StepSegment::After, false),
            (StepSegment::Before, false),
        ] {
            let mut all = steps(&graph);
            for s in all.iter_mut().filter(|s| s.id.as_str() == "turn_5_ship") {
                s.segment = Some(segment);
            }
            let found_id = integration_step(&graph, &all).map(|i| i.step_id);
            assert_eq!(found_id.is_some(), found, "{segment:?}");
        }
        Ok(())
    }

    #[test]
    fn integration_due_waits_for_settlement_and_ignores_integration_and_follow_up_cards() -> Res<()>
    {
        let mv = |c: &str, to: BoardColumn| EngineEvent::CardMoved {
            card_id: CardId::new(format!("crd_{c}")),
            to,
        };
        let ret = |c: &str| EngineEvent::CardReturned {
            card_id: CardId::new(format!("crd_{c}")),
        };
        let impl_turn = turn("impl", 1, json!({ "step_mode": "per_card_loop" }))?;
        let pre = SessionState::new(vec![impl_turn.clone()], std::num::NonZeroU32::MIN);
        assert_eq!(integration_due(&pre), None);

        let card_kind = |code: &str, kind: CardKind| EngineEvent::CardAdded {
            card: EngineCard {
                id: CardId::new(format!("crd_{code}")),
                code: code.to_owned(),
                depends_on_codes: Vec::new(),
                column: BoardColumn::Backlog,
                selected: true,
                kind,
                chat_draft: false,
            },
        };
        // Mixed board in round 1: A (Done), B (Blocked), C (returned), D (sent back),
        // E (deferred on D), R (Regression Done), I (Integration InProgress), F (FollowUp Backlog).
        let cards = [
            card("A", &[]),
            card("B", &[]),
            card("C", &[]),
            card("D", &[]),
            card("E", &["D"]),
            card_kind("R", CardKind::Regression),
            card_kind("I", CardKind::Integration),
            EngineEvent::CardAdded {
                card: EngineCard {
                    id: CardId::new("crd_F"),
                    code: "F".to_owned(),
                    depends_on_codes: Vec::new(),
                    column: BoardColumn::Backlog,
                    selected: false,
                    kind: CardKind::FollowUp,
                    chat_draft: false,
                },
            },
        ];
        let mut s = sess(vec![impl_turn.clone()], &cards)?;
        for c in ["A", "R", "D"] {
            s = pass(s, &key("impl", Some(c), 1)?)?;
        }
        s = run(
            s,
            &[
                mv("A", BoardColumn::Done),
                mv("R", BoardColumn::Done),
                mv("B", BoardColumn::Blocked),
                ret("C"),
                EngineEvent::VerdictGiven {
                    key: key("impl", Some("D"), 1)?,
                    approved: false,
                },
                mv("I", BoardColumn::InProgress),
            ],
        )?;
        let expected = Some(vec![CardId::new("crd_A"), CardId::new("crd_R")]);
        assert_eq!(integration_due(&s), expected);

        // A FollowUp card explicitly selected by the user IS counted and holds integration until Done.
        let mut with_fu = sess(vec![impl_turn], &[card_kind("F", CardKind::FollowUp)])?;
        if let Some(c) = with_fu.cards.iter_mut().find(|c| c.code == "F") {
            c.selected = true;
        }
        assert_eq!(integration_due(&with_fu), None);
        with_fu = pass(with_fu, &key("impl", Some("F"), 1)?)?;
        with_fu = run(with_fu, &[mv("F", BoardColumn::Done)])?;
        assert_eq!(integration_due(&with_fu), Some(vec![CardId::new("crd_F")]));

        // Unselected active card does not block; retrying Blocked card & wave-2 card DO block.
        let mut with_unselected = s.clone();
        with_unselected.cards.push(EngineCard {
            id: CardId::new("crd_U"),
            code: "U".to_owned(),
            depends_on_codes: Vec::new(),
            column: BoardColumn::InProgress,
            selected: false,
            kind: CardKind::Work,
            chat_draft: false,
        });
        assert_eq!(integration_due(&with_unselected), expected);
        let mut retrying_blocked = s.clone();
        retrying_blocked.units.insert(
            (
                flow_contracts::TurnId::new("trn_impl"),
                Some(CardId::new("crd_B")),
            ),
            super::super::state::Unit {
                attempt: std::num::NonZeroU32::MIN,
                round: 1,
                checks: 0,
                phase: UnitPhase::Retry,
                seq: 99,
            },
        );
        assert_eq!(integration_due(&retrying_blocked), None);
        assert_eq!(
            integration_due(&run(s.clone(), &[card("W2", &["A"])])?),
            None
        );

        // Any active work card (InProgress, ToTest, HumanReview, or unstarted Backlog) blocks it.
        for active_col in [
            BoardColumn::InProgress,
            BoardColumn::ToTest,
            BoardColumn::HumanReview,
            BoardColumn::Backlog,
        ] {
            let mut active = run(s.clone(), &[card("W", &[])])?;
            if active_col != BoardColumn::Backlog {
                active = run(active, &[mv("W", active_col)])?;
            }
            assert_eq!(integration_due(&active), None, "{active_col:?}");
        }

        // Round 2: round-1 Done cards and round-2 Integration Done are ignored; new round-2 Done triggers.
        let mut r2 = s;
        r2.max_rounds = std::num::NonZeroU32::new(2).ok_or("2")?;
        r2 = run(r2, &[EngineEvent::RoundStarted { round: 2 }])?;
        r2 = pass(r2, &key("impl", Some("I"), 1)?)?;
        r2 = run(
            r2,
            &[mv("I", BoardColumn::Done), ret("C"), ret("D"), ret("E")],
        )?;
        assert_eq!(integration_due(&r2), None);
        let mut r2_done = run(r2, &[card("N", &[])])?;
        r2_done = pass(r2_done, &key("impl", Some("N"), 1)?)?;
        r2_done = run(r2_done, &[mv("N", BoardColumn::Done)])?;
        assert_eq!(integration_due(&r2_done), Some(vec![CardId::new("crd_N")]));
        Ok(())
    }

    #[test]
    fn integration_end_classifies_loop_outcomes_and_clips_the_last_finding() {
        let nf = |s: Option<&str>| IntegrationEnd::NotFixed {
            finding: s.map(str::to_owned),
        };
        let approved = LoopOutcome::Approved { rounds: 2 };
        let limit = LoopOutcome::NotPassed {
            rounds: 3,
            reason: Some(BreakReason::MaxIterationsReached),
        };
        let quota = LoopOutcome::NotPassed {
            rounds: 1,
            reason: Some(BreakReason::QuotaTriggered {
                status: QuotaStatus::Warning {
                    message: "near limit".to_owned(),
                },
            }),
        };
        let no_reason = LoopOutcome::NotPassed {
            rounds: 0,
            reason: None,
        };
        let json_verdict = FlowValue::Json(json!({
            "approved": false,
            "finding": "Checkout returns 500.",
            "follow_ups": [{"title": "Add test", "brief": "Cover checkout."}]
        }));
        assert_eq!(verdict_approval(&json_verdict), Some(false));
        let summary_v = FlowValue::Json(json!({"summary": "Suite timed out."}));
        let reason_v = FlowValue::Json(json!({"reason": "No verifier ran."}));
        let bare_v = FlowValue::Json(json!({"approved": false}));

        for (outcome, changed, verdict, want) in [
            (&approved, false, None, IntegrationEnd::Clean),
            (&approved, true, None, IntegrationEnd::FixesToReview),
            (
                &limit,
                true,
                Some(&json_verdict),
                nf(Some("Checkout returns 500.")),
            ),
            (
                &quota,
                false,
                Some(&summary_v),
                nf(Some("Suite timed out.")),
            ),
            (&no_reason, false, None, nf(None)),
            (&no_reason, false, Some(&bare_v), nf(None)),
            (
                &LoopOutcome::NoChecker,
                false,
                Some(&reason_v),
                nf(Some("No verifier ran.")),
            ),
        ] {
            assert_eq!(integration_end(outcome, changed, verdict), want);
        }

        let long_utf8 =
            FlowValue::Text(format!("Rejected: {}", "é".repeat(MAX_FINDING_CHARS + 20)));
        let clipped = integration_end(&limit, false, Some(&long_utf8));
        let IntegrationEnd::NotFixed {
            finding: Some(text),
        } = clipped
        else {
            panic!("expected clipped finding, got {clipped:?}");
        };
        assert!(text.ends_with('…') && text.chars().count() == MAX_FINDING_CHARS + 1);
    }

    #[test]
    fn follow_ups_reads_json_verdicts_filters_clips_and_caps_at_ten() {
        assert!(follow_ups(&FlowValue::Text("approved".to_owned())).is_empty());
        assert!(follow_ups(&FlowValue::Skip).is_empty());
        assert!(follow_ups(&FlowValue::Json(json!({"approved": true}))).is_empty());

        let mut items = vec![
            json!({"title": "   ", "brief": "dropped"}),
            json!({"brief": "missing title"}),
            json!("not an object"),
            json!({
                "title": "€".repeat(MAX_TITLE_CHARS + 5),
                "brief": "😀".repeat(MAX_BRIEF_CHARS + 5),
                "folder_id": " fld_api "
            }),
            json!({"title": "Second", "folder_id": "  "}),
        ];
        for i in 3..=14 {
            items.push(json!({"title": format!("Item {i}"), "brief": "Detail"}));
        }
        let verdict = FlowValue::Json(json!({
            "approved": true,
            "summary": "All green.",
            "follow_ups": items
        }));
        let parsed = follow_ups(&verdict);
        assert_eq!(parsed.len(), MAX_FOLLOW_UPS);
        assert!(
            parsed[0].title.ends_with('…')
                && parsed[0].title.chars().count() == MAX_TITLE_CHARS + 1
        );
        assert!(
            parsed[0].brief.ends_with('…')
                && parsed[0].brief.chars().count() == MAX_BRIEF_CHARS + 1
        );
        assert_eq!(parsed[0].folder_id.as_deref(), Some("fld_api"));
        assert_eq!(
            (
                parsed[1].title.as_str(),
                parsed[1].brief.as_str(),
                &parsed[1].folder_id
            ),
            ("Second", "", &None)
        );
        assert_eq!(parsed[9].title, "Item 10");
    }

    #[test]
    fn integration_regression_and_follow_up_cards_keep_expected_fields() {
        let related = vec![CardId::new("crd_1"), CardId::new("crd_2")];
        let mut card = integration_card(
            SessionId::new("ses_1"),
            2,
            "INT-2".to_owned(),
            related.clone(),
            3,
            1_000,
        );
        assert_eq!(card.kind, Some(CardKind::Integration));
        assert_eq!(card.title, "Integration, round 2");
        assert_eq!(card.column, BoardColumn::InProgress);
        assert_eq!(
            (card.round, card.max_iterations, card.updated_at_utc_ms),
            (2, 3, 1_000)
        );
        assert_eq!(card.related_card_ids, Some(related));

        card.branch_name = Some("prometheon/card-ses_1-int-2".to_owned());
        card.commits_count = 4;
        card.total_tokens = 12_345;
        card.folder_id = Some("fld_main".to_owned());
        card.folder_commits = Some(vec![CardFolderCommits {
            folder_id: "fld_main".to_owned(),
            reviewed_sha: None,
            merged_base_sha: None,
            merged_head_sha: None,
        }]);

        let reg = regression_of(&card, Some(&"é".repeat(MAX_FINDING_CHARS + 10)));
        assert_eq!(reg.kind, Some(CardKind::Regression));
        assert_eq!(reg.preselected, Some(true));
        assert_eq!(reg.column, BoardColumn::Backlog);
        assert_eq!(reg.branch_name, card.branch_name);
        assert_eq!((reg.commits_count, reg.total_tokens), (4, 12_345));
        assert_eq!(reg.folder_commits, card.folder_commits);
        assert!(reg.brief.contains("Last finding: ") && reg.brief.ends_with('…'));

        let no_finding = regression_of(&card, None);
        assert!(
            no_finding
                .brief
                .ends_with("Integration ended without approval.")
        );
        let mut long_card = card.clone();
        long_card.brief = "€".repeat(MAX_BRIEF_CHARS + 50);
        let reg_long = regression_of(&long_card, Some("Still failing."));
        assert!(reg_long.brief.chars().count() <= MAX_BRIEF_CHARS);
        assert!(reg_long.brief.ends_with("Last finding: Still failing."));

        let explicit = follow_up_card(
            &card,
            "FU-1".to_owned(),
            &FollowUp {
                title: "Tighten CORS".to_owned(),
                brief: "Found during integration.".to_owned(),
                folder_id: Some("fld_other".to_owned()),
            },
            2_000,
        );
        let fallback = follow_up_card(
            &card,
            "FU-2".to_owned(),
            &FollowUp {
                title: "Cleanup".to_owned(),
                brief: String::new(),
                folder_id: None,
            },
            2_000,
        );
        for (fu, folder) in [(&explicit, "fld_other"), (&fallback, "fld_main")] {
            assert_eq!(fu.column, BoardColumn::Backlog);
            assert_eq!(fu.kind, Some(CardKind::FollowUp));
            assert_eq!(fu.related_card_ids, Some(vec![card.id.clone()]));
            assert_eq!(fu.folder_id.as_deref(), Some(folder));
        }
    }

    #[test]
    fn a_blank_summary_does_not_hide_the_reason_of_a_finding() {
        let verdict = FlowValue::Json(json!({"summary": " ", "reason": "the build fails"}));
        assert_eq!(
            verdict_finding(&verdict).as_deref(),
            Some("the build fails")
        );
    }

    #[test]
    fn a_text_finding_leaves_out_the_follow_ups_object() {
        let plain = FlowValue::Text(
            "rejected\nThe login check fails.\n\n{\"follow_ups\": [{\"title\": \"Tidy\", \"brief\": \"Later.\"}]}"
                .into(),
        );
        assert_eq!(
            verdict_finding(&plain).as_deref(),
            Some("The login check fails.")
        );
        assert_eq!(follow_ups(&plain).len(), 1);
        let fenced = FlowValue::Text(
            "rejected: The login check fails.\n```json\n{\"follow_ups\": []}\n```".into(),
        );
        assert_eq!(
            verdict_finding(&fenced).as_deref(),
            Some("The login check fails.")
        );
        let upper_fenced = FlowValue::Text(
            "rejected\nThe login check fails.\n```JSON\n{\"follow_ups\": []}\n```".into(),
        );
        assert_eq!(
            verdict_finding(&upper_fenced).as_deref(),
            Some("The login check fails.")
        );
        let none = FlowValue::Text("rejected\nThe login check fails.".into());
        assert_eq!(
            verdict_finding(&none).as_deref(),
            Some("The login check fails.")
        );
    }

    #[test]
    fn follow_ups_reads_text_verdicts_within_bounds_and_keeps_approval_unchanged() {
        let fu = |title: &str, brief: &str, folder: Option<&str>| FollowUp {
            title: title.to_owned(),
            brief: brief.to_owned(),
            folder_id: folder.map(str::to_owned),
        };
        let early_over_bound = format!(
            "approved\n{{\"follow_ups\":[{{\"title\":\"Too early\"}}]}}\n{}",
            "é".repeat(MAX_FOLLOW_UP_SCAN_BYTES)
        );
        let tail_over_bound = format!(
            "approved\n{}\n{{\"follow_ups\":[{{\"title\":\"Within tail\",\"brief\":\"ok\"}}]}}",
            "é".repeat(MAX_FOLLOW_UP_SCAN_BYTES)
        );
        let over_candidates = format!(
            "rejected\nChecks failed.\n{{\"follow_ups\":[{{\"title\":\"Buried\"}}]}}\n{}",
            "{\"follow_ups\": [".repeat(MAX_FOLLOW_UP_CANDIDATES + 4)
        );
        for (raw, want_approval, want_follow_ups) in [
            (
                "approved\nAll 18 checks pass.\n\n{\"follow_ups\": [{\"title\": \" Tighten CORS \", \"brief\": \" Lock origins. \", \"folder_id\": \" fld_api \"}]}".to_owned(),
                Some(true),
                vec![fu("Tighten CORS", "Lock origins.", Some("fld_api"))],
            ),
            (
                "rejected\nCheckout returns 500.\n\n```json\n{\n  \"approved\": true,\n  \"follow_ups\": [\n    {\"title\": \"Audit logs\", \"brief\": \"Record edits.\"}\n  ]\n}\n```".to_owned(),
                Some(false),
                vec![fu("Audit logs", "Record edits.", None)],
            ),
            (
                format!(
                    "rejected\nBad fence.\n\n```JSON\n{{\"follow_ups\": [{{\"title\": \"Oversize folder\", \"brief\": \"b\", \"folder_id\": \"{}\"}}]}}\n```",
                    "f".repeat(MAX_FOLDER_ID_CHARS + 1)
                ),
                Some(false),
                vec![fu("Oversize folder", "b", None)],
            ),
            (
                "approved\nExample: {\"follow_ups\": [{\"title\": \"Old\"}]}\nFinal: {\"follow_ups\": [{\"title\": \"Last wins\", \"brief\": \"B\"}]}\nStatus: {\"ok\": true}".to_owned(),
                Some(true),
                vec![fu("Last wins", "B", None)],
            ),
            (
                "approved\nServer replied {\"status\": 200, \"items\": []} with no issues.".to_owned(),
                Some(true),
                Vec::new(),
            ),
            (
                "approved\nBroken tail: {\"follow_ups\": [{\"title\": \"Unclosed\"".to_owned(),
                Some(true),
                Vec::new(),
            ),
            (
                "Looks fine\n{\"approved\": true, \"follow_ups\": [{\"title\": \"Still parsed\"}]}".to_owned(),
                None,
                vec![fu("Still parsed", "", None)],
            ),
            (early_over_bound, Some(true), Vec::new()),
            (tail_over_bound, Some(true), vec![fu("Within tail", "ok", None)]),
            (over_candidates, Some(false), Vec::new()),
        ] {
            let text_val = FlowValue::Text(raw.clone());
            assert_eq!(verdict_approval(&text_val), want_approval, "{raw}");
            assert_eq!(answer_approval(Some(&text_val), None), want_approval, "{raw}");
            let derived = answer_verdict(Some(&text_val), None).unwrap_or(FlowValue::Skip);
            assert_eq!(follow_ups(&derived), want_follow_ups, "{raw}");
        }

        let (r1, r2) = (CardId::new("crd_int_1"), CardId::new("crd_int_2"));
        let mut fu_card = follow_up_card(
            &integration_card(
                SessionId::new("ses_1"),
                1,
                "INT-1".to_owned(),
                Vec::new(),
                3,
                0,
            ),
            "FU-1".to_owned(),
            &fu("Tighten CORS", "Lock origins.", None),
            0,
        );
        for col in [
            BoardColumn::Backlog,
            BoardColumn::InProgress,
            BoardColumn::ToTest,
            BoardColumn::HumanReview,
            BoardColumn::Blocked,
        ] {
            fu_card.column = col;
            assert!(follow_up_blocks_duplicate(&fu_card, &r2), "{col:?}");
        }
        fu_card.column = BoardColumn::Done;
        fu_card.related_card_ids = Some(vec![r1.clone()]);
        assert!(!follow_up_blocks_duplicate(&fu_card, &r2));
        assert!(follow_up_blocks_duplicate(&fu_card, &r1));
        fu_card.column = BoardColumn::Backlog;
        fu_card.kind = Some(CardKind::Work);
        assert!(!follow_up_blocks_duplicate(&fu_card, &r2));
    }
}
