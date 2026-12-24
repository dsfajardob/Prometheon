//! Sizing a plan while it is made (EPC-007 FTR-SIZE, SIZE-02): which steps hear the appetite,
//! the prompt part that tells it, and what the plan fit check reads. Pure.
//!
//! Steps are known by their contract only (HC1): a planning step outputs `Cards`; the spec
//! step is the one skipped when the input is a spec, else the one with protected documents,
//! else the last `Text` step before the first `Cards` step.

use std::{collections::BTreeSet, fmt::Write as _, num::NonZeroU32};

use flow_contracts::{
    AppetiteChoice, BoardColumn, CardId, ComposedPromptPart, FlowAppetitePolicy, FlowTurnDef,
    OutputKind, PromptPartOrigin, SessionCard, SessionId, StepSegment, StepSkipCondition,
    StructuredCardDraft,
    catalog::{EstimateRange, HarnessEstimateDefaults},
};

use super::{
    appetite::{PlanFit, appetite_minutes},
    waves::compute_waves,
};

/// What a step does for the plan's size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanRole {
    /// Writes the specification: with `Auto` it names the size.
    Spec,
    /// Makes the cards: they must fit the appetite.
    Planning,
}

/// The flow's spec step, by contract. With a Cards step, only the steps before the first one
/// are considered; a step marked before or after the rounds never is.
#[must_use]
pub fn spec_step(steps: &[FlowTurnDef]) -> Option<&FlowTurnDef> {
    let main = steps
        .iter()
        .filter(|s| s.effective_segment() == StepSegment::Main);
    let mut ordered: Vec<&FlowTurnDef> = main.collect();
    ordered.sort_by_key(|s| s.order_index);
    let cards = (ordered.iter())
        .find(|s| s.output_kind == Some(OutputKind::Cards))
        .map(|s| s.order_index);
    ordered.retain(|s| cards.is_none_or(|c| s.order_index < c));
    let find = |hit: &dyn Fn(&FlowTurnDef) -> bool| ordered.iter().copied().find(|s| hit(s));
    let last_text = || {
        let text = |s: &&FlowTurnDef| s.output_kind == Some(OutputKind::Text);
        cards.and_then(|_| ordered.iter().copied().rfind(text))
    };
    find(&|s| s.skippable_when == Some(StepSkipCondition::InputIsSpec))
        .or_else(|| {
            find(&|s| {
                s.protected_documents
                    .as_ref()
                    .is_some_and(|d| !d.is_empty())
            })
        })
        .or_else(last_text)
}

/// Whether `step` (one of `steps`) is a planning step, the spec step or neither.
#[must_use]
pub fn plan_role(steps: &[FlowTurnDef], step: &FlowTurnDef) -> Option<PlanRole> {
    if step.output_kind == Some(OutputKind::Cards) {
        return Some(PlanRole::Planning);
    }
    (spec_step(steps).map(|s| &s.id) == Some(&step.id)).then_some(PlanRole::Spec)
}

/// The size a session is held to: the resolved one, else the chosen one unless it is `Auto`.
#[must_use]
pub fn held_to(
    chosen: Option<AppetiteChoice>,
    resolved: Option<AppetiteChoice>,
) -> Option<AppetiteChoice> {
    resolved.or(chosen.filter(|c| *c != AppetiteChoice::Auto))
}

/// The size as people read it: `Small`, `Medium`, `Large` (`Auto` while it is not resolved).
#[must_use]
pub const fn size_label(size: AppetiteChoice) -> &'static str {
    match size {
        AppetiteChoice::Auto => "Auto",
        AppetiteChoice::Small => "Small",
        AppetiteChoice::Medium => "Medium",
        AppetiteChoice::Large => "Large",
    }
}

/// Minutes with at most one decimal and no trailing `.0`: `22.5`, `90`.
#[must_use]
pub fn round_minutes(minutes: f64) -> String {
    let text = format!("{minutes:.1}");
    text.strip_suffix(".0")
        .map_or_else(|| text.clone(), str::to_owned)
}

/// A range of seconds in whole minutes, `5-12` (or `5` when both ends round alike).
fn minutes(range: EstimateRange) -> String {
    let (min, max) = (range.min.div_ceil(60), range.max.div_ceil(60));
    if min == max {
        min.to_string()
    } else {
        format!("{min}-{max}")
    }
}

/// The prompt part of a spec or planning step: the appetite and its minutes; for a spec step
/// with nothing held to yet, the `Size:` line to start with; for a planning step, the limit,
/// what a card of each size takes on this harness (`defaults`) and the `later` mark. A
/// planning step with nothing held to plans for Medium (a spec with no size line is Medium).
#[must_use]
pub fn appetite_part(
    role: PlanRole,
    held: Option<AppetiteChoice>,
    policy: &FlowAppetitePolicy,
    defaults: Option<&HarnessEstimateDefaults>,
) -> Option<ComposedPromptPart> {
    let mut content = String::from("## Appetite\n");
    let held = match (role, held) {
        (_, Some(held)) => held,
        (PlanRole::Planning, None) => AppetiteChoice::Medium,
        (PlanRole::Spec, None) => {
            let _ = write!(
                content,
                "Judge how big this work is. Start your answer with one line `Size: Small` (about \
                 {} minutes of agent work), `Size: Medium` (about {} minutes) or `Size: Large` \
                 (about {} minutes). If you write the specification to a file, start that file \
                 with the same line.",
                policy.small_minutes, policy.medium_minutes, policy.large_minutes
            );
            return Some(part(content));
        }
    };
    let appetite = appetite_minutes(policy, held)?;
    let _ = write!(
        content,
        "This session's appetite is {}: about {appetite} minutes of agent work.",
        size_label(held)
    );
    match role {
        PlanRole::Spec => content.push_str(" Keep the specification within it."),
        PlanRole::Planning => {
            let limit = round_minutes(policy.overflow_ratio * f64::from(appetite));
            let _ = write!(
                content,
                " The cards you plan may take at most {limit} minutes together."
            );
            if let Some(d) = defaults {
                let (s, m, l) = (d.s.duration_secs, d.m.duration_secs, d.l.duration_secs);
                let _ = write!(
                    content,
                    " On this CLI an S card takes about {} minutes, an M card {} and an L card {}.",
                    minutes(s),
                    minutes(m),
                    minutes(l)
                );
            }
            content.push_str(
                " Give each card a size (\"size\": \"S\", \"M\" or \"L\"). Mark the cards that do \
                 not fit with \"later\": true: they stay on the board for later.",
            );
        }
    }
    Some(part(content))
}

fn part(content: String) -> ComposedPromptPart {
    ComposedPromptPart {
        origin: PromptPartOrigin::RuntimeFooter,
        source: Some("appetite".to_owned()),
        content,
    }
}

/// Why a plan too big for the appetite is refused, naming the cards (`codes`) to mark later.
#[must_use]
pub fn plan_refusal(fit: &PlanFit, codes: &[&str]) -> String {
    format!(
        "The plan is too big for the appetite: its cards take about {} minutes and at most {} \
         minutes fit (an appetite of {} minutes). Mark these cards as later (\"later\": true), \
         keep them in the plan and hand it in again: {}.",
        round_minutes(fit.planned_minutes),
        round_minutes(fit.limit_minutes),
        fit.appetite_minutes,
        codes.join(", ")
    )
}

/// On a board that already holds cards, every draft that makes a new card must name its size;
/// the refusal names the cards that do not. `None` when all do, or the board is empty.
#[must_use]
pub fn missing_sizes(board: &[SessionCard], drafts: &[StructuredCardDraft]) -> Option<String> {
    if board.is_empty() {
        return None;
    }
    let codes: BTreeSet<&str> = board.iter().map(|c| c.code.as_str()).collect();
    fn code(d: &StructuredCardDraft) -> Option<&str> {
        d.code.as_deref().map(str::trim).filter(|c| !c.is_empty())
    }
    let no_size: Vec<String> = (drafts.iter())
        .filter(|d| d.size.is_none() && !code(d).is_some_and(|c| codes.contains(c)))
        .map(|d| code(d).map_or_else(|| format!("'{}'", d.title.trim()), str::to_owned))
        .collect();
    (!no_size.is_empty()).then(|| {
        format!(
            "The board already holds cards, so each new card must name its size (\"size\": \
             \"S\", \"M\" or \"L\"); these do not: {}.",
            no_size.join(", ")
        )
    })
}

/// The Backlog cards not put off for later (nor waiting on one), in the order they would be picked: the plan's
/// waves, then the cards in no wave, in board order.
#[must_use]
pub fn pick_order(
    session_id: &SessionId,
    cards: &[SessionCard],
    steps: &[FlowTurnDef],
    default_max_parallel_cards: Option<NonZeroU32>,
) -> Vec<CardId> {
    let plan = compute_waves(session_id.clone(), cards, steps, default_max_parallel_cards);
    let open = |c: &&SessionCard| {
        c.column == BoardColumn::Backlog
            && c.later != Some(true)
            && c.chat_draft != Some(true)
            && !plan.later_codes.contains(&c.code)
    };
    let in_waves = (plan.waves.iter().flat_map(|w| &w.card_codes))
        .filter_map(|code| cards.iter().filter(open).find(|c| &c.code == code));
    let mut order: Vec<CardId> = Vec::new();
    for card in in_waves.chain(cards.iter().filter(open)) {
        if !order.contains(&card.id) {
            order.push(card.id.clone());
        }
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn step(
        id: &str,
        order: u32,
        extra: serde_json::Value,
    ) -> Result<FlowTurnDef, serde_json::Error> {
        let mut value =
            serde_json::json!({"id": id, "order_index": order, "title": id, "description": ""});
        if let (Some(v), Some(e)) = (value.as_object_mut(), extra.as_object()) {
            v.extend(e.clone());
        }
        serde_json::from_value(value)
    }

    #[test]
    fn steps_are_known_by_contract_and_the_part_says_the_appetite() -> TestResult {
        use serde_json::json;
        let text = json!({"output_kind": "Text"});
        let (brief, spec) = (step("a", 1, text.clone())?, step("b", 2, text.clone())?);
        let plan = step("c", 3, json!({"output_kind": "Cards"}))?;
        let after = step("d", 4, text)?;
        let skippable = step("e", 5, json!({"skippable_when": "input_is_spec"}))?;
        let protected = step("f", 6, json!({"protected_documents": ["spec.md"]}))?;
        // A step after the first Cards step is never the spec step.
        let flows: [(Vec<FlowTurnDef>, &str); 4] = [
            (
                vec![brief.clone(), spec.clone(), plan.clone(), after.clone()],
                "b",
            ),
            (vec![spec.clone(), plan.clone(), protected.clone()], "b"),
            (vec![spec.clone(), protected.clone()], "f"),
            (vec![protected, skippable], "e"),
        ];
        for (steps, want) in flows {
            assert_eq!(spec_step(&steps).map(|s| s.id.as_str()), Some(want));
        }
        let steps = [brief.clone(), spec.clone(), plan.clone(), after.clone()];
        let roles: Vec<_> = steps.iter().map(|s| plan_role(&steps, s)).collect();
        assert_eq!(
            roles,
            [None, Some(PlanRole::Spec), Some(PlanRole::Planning), None]
        );
        assert_eq!(held_to(Some(AppetiteChoice::Auto), None), None);
        assert_eq!(
            held_to(Some(AppetiteChoice::Small), None),
            Some(AppetiteChoice::Small)
        );
        let policy = FlowAppetitePolicy::default();
        let defaults: HarnessEstimateDefaults = serde_json::from_value(json!({
            "s": {"duration_secs": {"min": 120, "max": 360}, "tokens": {"min": 1, "max": 2}},
            "m": {"duration_secs": {"min": 240, "max": 720}, "tokens": {"min": 1, "max": 2}},
            "l": {"duration_secs": {"min": 480, "max": 1200}, "tokens": {"min": 1, "max": 2}},
            "integration": {"duration_secs": {"min": 1, "max": 2}, "tokens": {"min": 1, "max": 2}},
            "cache_read_ratio": 0.5}))?;
        let cases = [
            (
                PlanRole::Spec,
                None,
                "Start your answer with one line `Size: Small` (about 15 minutes",
            ),
            (
                PlanRole::Spec,
                Some(AppetiteChoice::Large),
                "appetite is Large: about 240 minutes of agent work. Keep",
            ),
            (
                PlanRole::Planning,
                None,
                "appetite is Medium: about 60 minutes of agent work. The cards you plan may take at most 90 minutes",
            ),
            (
                PlanRole::Planning,
                Some(AppetiteChoice::Small),
                "at most 22.5 minutes together. On this CLI an S card takes about 2-6 minutes, an M card 4-12 and an L card 8-20.",
            ),
        ];
        for (role, held, want) in cases {
            let part = appetite_part(role, held, &policy, Some(&defaults)).ok_or("part")?;
            assert!(part.content.contains(want), "{}", part.content);
        }
        let odd = FlowAppetitePolicy {
            medium_minutes: 45,
            overflow_ratio: 1.1,
            ..policy
        };
        let part = appetite_part(PlanRole::Planning, None, &odd, None).ok_or("part")?;
        assert!(
            part.content.contains("at most 49.5 minutes"),
            "{}",
            part.content
        );
        assert_eq!(
            (round_minutes(22.5), round_minutes(90.0)),
            ("22.5".to_owned(), "90".to_owned())
        );
        Ok(())
    }

    /// A step marked before the rounds is never the spec step, even a `Text` one with
    /// protected documents: it is not asked for the `Size:` line; the main step after it is.
    #[test]
    fn a_before_text_step_is_not_the_spec_step() -> TestResult {
        use serde_json::json;
        let plan = step("plan", 3, json!({"output_kind": "Cards"}))?;
        let spec = step("spec", 2, json!({"output_kind": "Text", "segment": "main"}))?;
        let before = json!({"output_kind": "Text", "segment": "before"});
        let research = step("research", 1, before.clone())?;
        let mut kept = before;
        kept["protected_documents"] = json!(["spec.md"]);
        let kept = step("research", 1, kept)?;
        for (steps, want) in [
            (vec![research.clone(), plan.clone()], None),
            (vec![kept.clone(), plan.clone()], None),
            (vec![research.clone(), spec, plan], Some("spec")),
        ] {
            assert_eq!(spec_step(&steps).map(|s| s.id.as_str()), want);
            let first = steps.first().ok_or("steps")?;
            assert_eq!(plan_role(&steps, first), None);
        }
        Ok(())
    }

    #[test]
    fn a_new_card_on_a_board_with_cards_names_its_size() -> TestResult {
        let card: SessionCard = serde_json::from_value(
            serde_json::json!({"id": "crd", "session_id": "ses",
            "code": "K-1", "title": "C", "brief": "", "column": "Backlog", "group_name": null, "tags": [],
            "depends_on_codes": [], "assigned_agent_name": null, "author_name": "A", "round": 1, "iteration": 1,
            "max_iterations": 3, "size": "M", "branch_name": null, "commits_count": 0, "passed_qa_first_try": false,
            "sent_back_count": 0, "total_tokens": 0, "updated_at_utc_ms": 1}),
        )?;
        let draft = |code: Option<&str>,
                     size: Option<&str>|
         -> Result<StructuredCardDraft, serde_json::Error> {
            serde_json::from_value(
                serde_json::json!({"code": code, "title": " New ", "brief": "", "size": size}),
            )
        };
        let board = std::slice::from_ref(&card);
        let cases = [
            (&[][..], vec![draft(None, None)?], None),
            (
                board,
                vec![draft(Some("K-1"), None)?, draft(None, Some("S"))?],
                None,
            ),
            (
                board,
                vec![draft(None, None)?, draft(Some("K-2"), None)?],
                Some("these do not: 'New', K-2."),
            ),
        ];
        for (board, drafts, want) in cases {
            let got = missing_sizes(board, &drafts);
            assert_eq!(got.is_some(), want.is_some(), "{got:?}");
            if let (Some(got), Some(want)) = (got, want) {
                assert!(got.ends_with(want), "{got}");
            }
        }
        let later = SessionCard {
            id: CardId::new("crd_2"),
            code: "K-2".to_owned(),
            later: Some(true),
            ..card.clone()
        };
        let waiting = SessionCard {
            id: CardId::new("crd_3"),
            code: "K-3".to_owned(),
            depends_on_codes: vec!["K-2".to_owned()],
            ..card.clone()
        };
        let chat_draft = SessionCard {
            id: CardId::new("crd_4"),
            code: "K-4".to_owned(),
            chat_draft: Some(true),
            ..card.clone()
        };
        let order = pick_order(
            &SessionId::new("ses"),
            &[later, waiting, chat_draft, card],
            &[],
            None,
        );
        assert_eq!(order, [CardId::new("crd")]);
        Ok(())
    }
}
