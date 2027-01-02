//! A session's plan: the waves of cards that may run together, the longest chain, the cards
//! waiting on a Blocked card, the dependency cycle guard and the card selection helpers. Cards
//! are named by code, as in `depends_on_codes`. Done cards satisfy their dependents and are in
//! no wave; cards put off for later (and the cards that wait on them) are in no wave, never
//! preselected and never picked by YOLO. A dependency on a code no card has is never satisfied
//! (as in `decide`): like a Blocked prerequisite, it has no edge and does not move the card to
//! a later wave, but the card and every card waiting on it wait on a missing card. Pure.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};

use flow_contracts::{
    BoardColumn, CardDependencyEdge, CardId, CardKind, FlowTurnDef, PlanWave, SessionCard,
    SessionId, SessionPlanResponse, StepMode,
};

use super::decide::CardsAtOnce;

/// A dependency cycle among cards, in the order each card waits for the next; the first code
/// comes again at the end (`["A-1", "A-1"]` for a card that waits for itself).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DependencyCycle {
    pub codes: Vec<String>,
}

/// What YOLO chooses at a select-cards gate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum YoloPick {
    /// The Backlog cards to run (none put off for later).
    Cards(Vec<CardId>),
    /// Only cards put off for later are left on the Backlog: YOLO ends here and says which.
    OnlyLaterLeft {
        later_codes: Vec<String>,
        summary: String,
    },
}

impl Default for YoloPick {
    fn default() -> Self {
        Self::Cards(Vec::new())
    }
}

/// The cards by index, with each code's card (the first, when a code repeats).
struct Graph<'a> {
    cards: &'a [SessionCard],
    by_code: BTreeMap<&'a str, usize>,
}

impl<'a> Graph<'a> {
    fn new(cards: &'a [SessionCard]) -> Self {
        let mut by_code = BTreeMap::new();
        for (i, card) in cards.iter().enumerate() {
            by_code.entry(card.code.as_str()).or_insert(i);
        }
        Self { cards, by_code }
    }

    fn prerequisites(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        let deps = self.cards.get(i).map(|c| c.depends_on_codes.as_slice());
        let deps = deps.unwrap_or_default().iter();
        deps.filter_map(|code| self.by_code.get(code.as_str()).copied())
    }

    /// The card waits for a code no card has.
    fn missing_prerequisite(&self, i: usize) -> bool {
        let deps = self.cards.get(i).map(|c| c.depends_on_codes.as_slice());
        let mut deps = deps.unwrap_or_default().iter();
        deps.any(|code| !self.by_code.contains_key(code.as_str()))
    }

    fn done(&self, i: usize) -> bool {
        self.cards
            .get(i)
            .is_some_and(|c| c.column == BoardColumn::Done)
    }

    fn codes(&self, picked: impl Fn(usize) -> bool) -> Vec<String> {
        let cards = self.cards.iter().enumerate();
        cards
            .filter(|(i, _)| picked(*i))
            .map(|(_, c)| c.code.clone())
            .collect()
    }
}

/// The waves (card indexes, in card order) and the cards put off for later.
struct Analysis {
    waves: Vec<Vec<usize>>,
    deferred: BTreeSet<usize>,
}

fn is_excluded_from_waves(card: &SessionCard) -> bool {
    card.later == Some(true) || card.chat_draft == Some(true)
}

fn analyse(g: &Graph<'_>) -> Analysis {
    let n = g.cards.len();
    let mut deferred: BTreeSet<usize> = (0..n)
        .filter(|&i| !g.done(i) && g.cards.get(i).is_some_and(is_excluded_from_waves))
        .collect();
    // A card waiting on a card put off for later (or an unaccepted chat draft) cannot run before it either.
    loop {
        let more: Vec<usize> = (0..n)
            .filter(|&i| !g.done(i) && !deferred.contains(&i))
            .filter(|&i| g.prerequisites(i).any(|p| deferred.contains(&p)))
            .collect();
        if more.is_empty() {
            break;
        }
        deferred.extend(more);
    }
    // Wave by wave: a card joins once every prerequisite is Done or in an earlier wave. Cards
    // of a cycle never join, so this always ends.
    let mut placed = BTreeSet::new();
    let mut waves = Vec::new();
    loop {
        let wave: Vec<usize> = (0..n)
            .filter(|&i| !g.done(i) && !deferred.contains(&i) && !placed.contains(&i))
            .filter(|&i| g.prerequisites(i).all(|p| g.done(p) || placed.contains(&p)))
            .collect();
        if wave.is_empty() {
            break;
        }
        placed.extend(wave.iter().copied());
        waves.push(wave);
    }
    Analysis { waves, deferred }
}

/// The session's plan from its cards. `steps` are the steps the session runs; `cap` is what the
/// session says about how many cards run at once ([`CardsAtOnce::of`]).
#[must_use]
pub fn compute_waves(
    session_id: SessionId,
    cards: &[SessionCard],
    steps: &[FlowTurnDef],
    cap: CardsAtOnce,
) -> SessionPlanResponse {
    let g = Graph::new(cards);
    let Analysis { waves, deferred } = analyse(&g);
    let mut critical: BTreeMap<usize, (usize, Option<usize>)> = BTreeMap::new();
    let mut waiting = BTreeSet::new();
    let blocked = |i: usize| {
        g.cards
            .get(i)
            .is_some_and(|c| c.column == BoardColumn::Blocked)
    };
    for &i in waves.iter().flatten() {
        // Every prerequisite still to do is in an earlier wave, so it is already measured.
        let mut best: (usize, Option<usize>) = (1, None);
        if g.missing_prerequisite(i) {
            waiting.insert(i);
        }
        for p in g.prerequisites(i) {
            if let Some(&(len, _)) = critical.get(&p) {
                if len.saturating_add(1) > best.0 {
                    best = (len.saturating_add(1), Some(p));
                }
                if blocked(p) || waiting.contains(&p) {
                    waiting.insert(i);
                }
            }
        }
        critical.insert(i, best);
    }
    let mut end = None::<(usize, usize)>;
    for &i in waves.iter().flatten() {
        let len = critical.get(&i).map_or(0, |c| c.0);
        if end.is_none_or(|(_, longest)| len > longest) {
            end = Some((i, len));
        }
    }
    let mut chain = Vec::new();
    let mut at = end.map(|(i, _)| i);
    while let Some(i) = at {
        chain.extend(g.cards.get(i).map(|c| c.code.clone()));
        at = critical.get(&i).and_then(|c| c.1);
    }
    chain.reverse();
    let mut number = NonZeroU32::MIN;
    let mut plan_waves = Vec::new();
    for wave in &waves {
        let card_codes = g.codes(|i| wave.contains(&i));
        plan_waves.push(PlanWave { number, card_codes });
        number = number.saturating_add(1);
    }
    let edges = (0..cards.len())
        .flat_map(|i| g.prerequisites(i).map(move |p| (p, i)))
        .filter_map(|(p, i)| {
            Some(CardDependencyEdge {
                prerequisite_code: cards.get(p)?.code.clone(),
                card_code: cards.get(i)?.code.clone(),
            })
        })
        .collect();
    let per_card = steps
        .iter()
        .find(|s| s.step_mode == Some(StepMode::PerCardLoop));
    SessionPlanResponse {
        session_id,
        waves: plan_waves,
        edges,
        critical_path_codes: chain,
        max_parallel_cards: per_card.map(|s| cap.for_step(s.max_parallel_cards)),
        later_codes: g.codes(|i| deferred.contains(&i)),
        waiting_on_blocked_codes: g.codes(|i| waiting.contains(&i)),
        preselected_codes: preselected_codes(cards),
    }
}

/// Refuses a card list in which a card waits, directly or through other cards, for itself.
pub fn validate_card_dependency_graph(cards: &[SessionCard]) -> Result<(), DependencyCycle> {
    let g = Graph::new(cards);
    // 0 unseen, 1 on the current path, 2 finished.
    let mut mark = vec![0u8; cards.len()];
    let mut path = Vec::new();
    for i in 0..cards.len() {
        if let Some(cycle) = find_cycle(&g, i, &mut mark, &mut path) {
            return Err(DependencyCycle {
                codes: cycle
                    .into_iter()
                    .filter_map(|i| cards.get(i).map(|c| c.code.clone()))
                    .collect(),
            });
        }
    }
    Ok(())
}

fn find_cycle(
    g: &Graph<'_>,
    i: usize,
    mark: &mut [u8],
    path: &mut Vec<usize>,
) -> Option<Vec<usize>> {
    match mark.get(i).copied() {
        Some(1) => {
            let from = path.iter().position(|&p| p == i)?;
            let mut cycle = path.get(from..)?.to_vec();
            cycle.push(i);
            return Some(cycle);
        }
        Some(0) => {}
        Some(_) | None => return None,
    }
    *mark.get_mut(i)? = 1;
    path.push(i);
    for p in g.prerequisites(i) {
        if let Some(cycle) = find_cycle(g, p, mark, path) {
            return Some(cycle);
        }
    }
    path.pop();
    *mark.get_mut(i)? = 2;
    None
}

/// Every card `code` waits for, directly or through other cards, that is not Done, in card
/// order: choosing the card chooses these too.
#[must_use]
pub fn transitive_prerequisites(cards: &[SessionCard], code: &str) -> Vec<String> {
    let g = Graph::new(cards);
    let mut seen = BTreeSet::new();
    let mut stack: Vec<usize> = g.by_code.get(code).copied().into_iter().collect();
    while let Some(i) = stack.pop() {
        for p in g.prerequisites(i) {
            if !g.done(p) && seen.insert(p) {
                stack.push(p);
            }
        }
    }
    g.codes(|i| seen.contains(&i))
}

const fn auto_pickable(kind: Option<CardKind>) -> bool {
    match kind {
        None | Some(CardKind::Work | CardKind::Regression | CardKind::ConflictFix) => true,
        Some(CardKind::Integration | CardKind::FollowUp) => false,
    }
}

/// The cards ticked in advance at the next selection: the Backlog cards of wave 1 (excluding
/// Integration and FollowUp cards, which a flow never picks by itself).
#[must_use]
pub fn preselected_codes(cards: &[SessionCard]) -> Vec<String> {
    let g = Graph::new(cards);
    let first = analyse(&g).waves.into_iter().next().unwrap_or_default();
    let pickable = |i: usize| {
        g.cards.get(i).is_some_and(|c| {
            c.column == BoardColumn::Backlog && c.chat_draft != Some(true) && auto_pickable(c.kind)
        })
    };
    // A card waiting on a missing card never runs, so it is never ticked in advance.
    g.codes(|i| first.contains(&i) && pickable(i) && !g.missing_prerequisite(i))
}

/// What YOLO chooses at a select-cards gate: every Backlog card not put off for later (excluding
/// Integration and FollowUp cards, which a flow never picks by itself), or
/// the end of YOLO when no other Backlog card remains (cards still at work aside). A card
/// whose direct prerequisite is on the board, not Done and not picked (Blocked, in Human
/// review, at work, or an unpicked FollowUp card), and each card waiting on such a card, is left
/// out: the choice passes the check a person's choice passes (`progress::unchosen_prerequisite`).
#[must_use]
pub fn yolo_pick(cards: &[SessionCard]) -> YoloPick {
    let g = Graph::new(cards);
    let Analysis { deferred, .. } = analyse(&g);
    let backlog = |i: usize| {
        g.cards
            .get(i)
            .is_some_and(|c| c.column == BoardColumn::Backlog)
    };
    let pickable_kind = |i: usize| g.cards.get(i).is_some_and(|c| auto_pickable(c.kind));
    let mut pickable: Vec<usize> = (0..cards.len())
        .filter(|&i| backlog(i) && pickable_kind(i) && !deferred.contains(&i))
        .collect();
    let any_pickable = !pickable.is_empty();
    loop {
        let picked = pickable.clone();
        let unpicked = |code: &String| {
            let mut holders = (0..cards.len())
                .filter(|&j| cards.get(j).is_some_and(|d| &d.code == code))
                .peekable();
            holders.peek().is_some() && holders.all(|j| !g.done(j) && !picked.contains(&j))
        };
        let deps = |i: usize| cards.get(i).map(|c| c.depends_on_codes.as_slice());
        pickable.retain(|&i| !deps(i).unwrap_or_default().iter().any(unpicked));
        if pickable.len() == picked.len() {
            break;
        }
    }
    let later_backlog = |i: usize| backlog(i) && deferred.contains(&i);
    if !any_pickable && (0..cards.len()).any(later_backlog) {
        let later_codes = g.codes(later_backlog);
        let any_draft = (0..cards.len())
            .any(|i| later_backlog(i) && cards.get(i).is_some_and(|c| c.chat_draft == Some(true)));
        let summary = if any_draft {
            format!(
                "Only unaccepted draft cards or cards put off for later are left to choose ({}); YOLO stops here until you accept or choose them.",
                later_codes.join(", ")
            )
        } else {
            format!(
                "Only cards put off for later are left to choose ({}); YOLO stops here until you choose them.",
                later_codes.join(", ")
            )
        };
        return YoloPick::OnlyLaterLeft {
            later_codes,
            summary,
        };
    }
    let picked = pickable.into_iter().filter_map(|i| cards.get(i));
    YoloPick::Cards(picked.map(|c| c.id.clone()).collect())
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        CardsBy, CreateSessionRequest, FlowConfigFile, FlowValue, TurnId, tools::ToolGrantSet,
    };
    use serde_json::json;

    use super::super::{
        decide::{
            EngineCommand, decide,
            tests::{Res, card as engine_card, key, pass, run, sess, turn},
        },
        launch::skipped_step_ids,
        spec_check::{CheckContext, CheckEvent, CheckPhase, step_check},
        state::{EngineEvent, PlannedTurn, SessionState},
    };
    use super::*;

    fn card(code: &str, column: &str, deps: &[&str], later: bool) -> Res<SessionCard> {
        serde_json::from_value(json!({
            "id": format!("crd_{code}"), "session_id": "ses_1", "code": code, "title": code,
            "brief": "", "column": column, "group_name": null, "tags": [], "depends_on_codes": deps,
            "author_name": "u", "round": 0, "iteration": 0, "max_iterations": 1, "size": "M",
            "branch_name": null, "commits_count": 0, "passed_qa_first_try": false,
            "sent_back_count": 0, "total_tokens": 0, "updated_at_utc_ms": 0, "later": later,
        }))
        .map_err(|e| e.to_string())
    }

    fn backlog(code: &str, deps: &[&str]) -> Res<SessionCard> {
        card(code, "Backlog", deps, false)
    }

    fn plan(cards: &[SessionCard]) -> Res<SessionPlanResponse> {
        Ok(compute_waves(
            SessionId::new("ses_1"),
            cards,
            &[],
            CardsAtOnce::default(),
        ))
    }

    fn strs(codes: &[&str]) -> Vec<String> {
        codes.iter().map(|c| (*c).to_owned()).collect()
    }

    #[test]
    fn waves_skip_done_cards_follow_the_longest_chain_and_flag_cards_behind_blocked_ones() -> Res<()>
    {
        // (cards, waves, longest chain, later, waiting on a Blocked card)
        type Case = (Vec<SessionCard>, Vec<Vec<&'static str>>, Vec<&'static str>);
        let cases: Vec<(Case, Vec<&str>, Vec<&str>)> = vec![
            (
                (
                    vec![
                        card("A", "Done", &[], false)?,
                        backlog("B", &["A"])?,
                        backlog("C", &["B"])?,
                        backlog("D", &["A"])?,
                    ],
                    vec![vec!["B", "D"], vec!["C"]],
                    vec!["B", "C"],
                ),
                vec![],
                vec![],
            ),
            (
                (
                    vec![
                        card("A", "Blocked", &[], false)?,
                        backlog("B", &["A"])?,
                        backlog("C", &["B"])?,
                        backlog("E", &[])?,
                    ],
                    vec![vec!["A", "E"], vec!["B"], vec!["C"]],
                    vec!["A", "B", "C"],
                ),
                vec![],
                vec!["B", "C"],
            ),
            (
                (
                    vec![
                        card("A", "Backlog", &[], true)?,
                        backlog("B", &["A"])?,
                        backlog("C", &["Z"])?,
                        backlog("F", &["C"])?,
                    ],
                    vec![vec!["C"], vec!["F"]],
                    vec!["C", "F"],
                ),
                vec!["A", "B"],
                vec!["C", "F"],
            ),
            (
                (
                    vec![
                        backlog("A", &[])?,
                        backlog("B", &["A"])?,
                        backlog("C", &["A"])?,
                        backlog("D", &["C"])?,
                        backlog("E", &["B", "D"])?,
                    ],
                    vec![vec!["A"], vec!["B", "C"], vec!["D"], vec!["E"]],
                    vec!["A", "C", "D", "E"],
                ),
                vec![],
                vec![],
            ),
        ];
        for ((cards, waves, chain), later, waiting) in cases {
            let p = plan(&cards)?;
            let got: Vec<Vec<String>> = p.waves.iter().map(|w| w.card_codes.clone()).collect();
            let want: Vec<Vec<String>> = waves.iter().map(|w| strs(w)).collect();
            assert_eq!(got, want, "{chain:?}");
            let numbers: Vec<u32> = p.waves.iter().map(|w| w.number.get()).collect();
            assert_eq!(
                numbers,
                (1..=u32::try_from(want.len()).map_err(|e| e.to_string())?).collect::<Vec<_>>()
            );
            assert_eq!(p.critical_path_codes, strs(&chain));
            assert_eq!(p.later_codes, strs(&later));
            assert_eq!(p.waiting_on_blocked_codes, strs(&waiting));
            let edges: usize = cards
                .iter()
                .map(|c| c.depends_on_codes.iter().filter(|d| *d != "Z").count())
                .sum();
            assert_eq!(p.edges.len(), edges);
        }
        // The parallel limit: the person's choice, else the per-card step's own, else the
        // session default; none without a per-card step.
        let step = |extra| turn("s", 1, extra).map(|t| t.step);
        let (four, six) = (NonZeroU32::new(4), NonZeroU32::new(6));
        let capped = json!({"step_mode": "per_card_loop", "max_parallel_cards": 3});
        for (steps, default, chosen, want) in [
            (vec![step(json!({}))?], four, None, None),
            (vec![step(capped.clone())?], four, None, NonZeroU32::new(3)),
            (
                vec![step(json!({"step_mode": "per_card_loop"}))?],
                four,
                None,
                four,
            ),
            (vec![step(capped)?], four, six, six),
        ] {
            let cap = CardsAtOnce {
                chosen,
                launch_default: default,
            };
            let p = compute_waves(SessionId::new("ses_1"), &[], &steps, cap);
            assert_eq!(p.max_parallel_cards, want);
        }
        Ok(())
    }

    #[test]
    fn a_dependency_cycle_is_refused_and_named() -> Res<()> {
        let cases = [
            (vec![backlog("A", &["A"])?], Some(vec!["A", "A"])),
            (
                vec![
                    backlog("A", &["C"])?,
                    backlog("B", &["A"])?,
                    backlog("C", &["B"])?,
                ],
                Some(vec!["A", "C", "B", "A"]),
            ),
            (
                vec![card("A", "Done", &["B"], false)?, backlog("B", &["A"])?],
                Some(vec!["A", "B", "A"]),
            ),
            (
                vec![
                    backlog("A", &[])?,
                    backlog("B", &["A"])?,
                    backlog("C", &["A", "Z"])?,
                    backlog("D", &["B", "C"])?,
                ],
                None,
            ),
        ];
        for (cards, cycle) in cases {
            let want = cycle.map(|c| DependencyCycle { codes: strs(&c) });
            assert_eq!(validate_card_dependency_graph(&cards).err(), want);
        }
        Ok(())
    }

    #[test]
    fn selection_takes_prerequisites_and_wave_one_and_yolo_leaves_later_cards() -> Res<()> {
        let cards = vec![
            card("A", "Done", &[], false)?,
            backlog("B", &["A"])?,
            backlog("C", &["B"])?,
            backlog("G", &["C"])?,
            card("D", "Backlog", &[], true)?,
            backlog("E", &["D"])?,
        ];
        assert_eq!(transitive_prerequisites(&cards, "G"), strs(&["B", "C"]));
        assert_eq!(transitive_prerequisites(&cards, "E"), strs(&["D"]));
        assert_eq!(preselected_codes(&cards), strs(&["B"]));
        let with_missing = vec![backlog("M", &["Z"])?, backlog("N", &[])?];
        assert_eq!(preselected_codes(&with_missing), strs(&["N"]));
        // The plan carries the same preselection, not wave 1 wholesale.
        let mixed = vec![card("K", "Blocked", &[], false)?, backlog("L", &[])?];
        assert_eq!(plan(&mixed)?.waves[0].card_codes, strs(&["K", "L"]));
        assert_eq!(plan(&mixed)?.preselected_codes, strs(&["L"]));
        assert_eq!(plan(&with_missing)?.preselected_codes, strs(&["N"]));
        let done = |code: &str, deps: &[&str]| card(code, "Done", deps, false);
        let only_later = vec![
            done("A", &[])?,
            card("B", "InProgress", &[], false)?,
            card("C", "Blocked", &[], false)?,
            cards[4].clone(),
            cards[5].clone(),
        ];
        let ids = |codes: &[&str]| {
            codes
                .iter()
                .map(|c| CardId::new(format!("crd_{c}")))
                .collect()
        };
        for (cards, want) in [
            (cards, YoloPick::Cards(ids(&["B", "C", "G"]))),
            (
                only_later,
                YoloPick::OnlyLaterLeft {
                    later_codes: strs(&["D", "E"]),
                    summary: "Only cards put off for later are left to choose (D, E); YOLO stops here until you choose them.".to_owned(),
                },
            ),
            (vec![done("A", &[])?], YoloPick::Cards(Vec::new())),
        ] {
            assert_eq!(yolo_pick(&cards), want);
        }

        // FollowUp and Integration cards are never preselected or picked by YOLO, while
        // Regression and ConflictFix cards are.
        let with_kind = |code: &str, kind: CardKind| -> Res<SessionCard> {
            let mut c = backlog(code, &[])?;
            c.kind = Some(kind);
            Ok(c)
        };
        let mut dep_on_fu = backlog("W2", &["FU"])?;
        dep_on_fu.kind = Some(CardKind::Work);
        let by_kind = vec![
            with_kind("W1", CardKind::Work)?,
            with_kind("REG", CardKind::Regression)?,
            with_kind("CF", CardKind::ConflictFix)?,
            with_kind("FU", CardKind::FollowUp)?,
            with_kind("INT", CardKind::Integration)?,
            dep_on_fu,
        ];
        assert_eq!(preselected_codes(&by_kind), strs(&["W1", "REG", "CF"]));
        assert_eq!(
            yolo_pick(&by_kind),
            YoloPick::Cards(ids(&["W1", "REG", "CF"]))
        );
        let only_follow_up = vec![done("A", &[])?, with_kind("FU", CardKind::FollowUp)?];
        assert_eq!(preselected_codes(&only_follow_up), Vec::<String>::new());
        assert_eq!(yolo_pick(&only_follow_up), YoloPick::Cards(Vec::new()));

        // Chat-created draft cards (`chat_draft: Some(true)`) and cards waiting on them stay out
        // of active waves, preselection, and YOLO picks until accepted (`chat_draft: None`).
        let mut draft_card = backlog("DR", &[])?;
        draft_card.chat_draft = Some(true);
        let waits_on_draft = backlog("WD", &["DR"])?;
        let ready = backlog("RD", &[])?;
        let with_drafts = vec![draft_card.clone(), waits_on_draft, ready];
        assert_eq!(plan(&with_drafts)?.waves[0].card_codes, strs(&["RD"]));
        assert_eq!(preselected_codes(&with_drafts), strs(&["RD"]));
        assert_eq!(yolo_pick(&with_drafts), YoloPick::Cards(ids(&["RD"])));
        let only_draft = vec![done("A", &[])?, draft_card.clone()];
        assert!(matches!(
            yolo_pick(&only_draft),
            YoloPick::OnlyLaterLeft { .. }
        ));
        draft_card.chat_draft = None;
        let accepted = vec![draft_card, backlog("WD", &["DR"])?];
        assert_eq!(preselected_codes(&accepted), strs(&["DR"]));
        assert_eq!(yolo_pick(&accepted), YoloPick::Cards(ids(&["DR", "WD"])));
        Ok(())
    }

    /// YOLO leaves out a Backlog card whose direct prerequisite is on the board, not Done and
    /// not picked, and each card waiting on it; what it picks passes a person's check.
    #[test]
    fn yolo_leaves_out_a_card_whose_prerequisite_is_on_the_board_and_not_picked() -> Res<()> {
        use super::super::progress::unchosen_prerequisite;
        for prerequisite in [
            "Blocked",
            "HumanReview",
            "InProgress",
            "ToTest",
            "Done",
            "Backlog",
        ] {
            let cards = vec![
                card("P", prerequisite, &[], false)?,
                backlog("A", &["P"])?,
                backlog("B", &["A"])?,
                backlog("C", &[])?,
            ];
            let YoloPick::Cards(picked) = yolo_pick(&cards) else {
                return Err("YOLO picked no cards".into());
            };
            let codes: Vec<String> = picked.iter().map(|id| id.0.replace("crd_", "")).collect();
            let want = match prerequisite {
                "Done" => strs(&["A", "B", "C"]),
                "Backlog" => strs(&["P", "A", "B", "C"]),
                _ => strs(&["C"]),
            };
            assert_eq!(codes, want, "{prerequisite}");
            let ids: Vec<String> = picked.into_iter().map(|id| id.0).collect();
            assert!(
                unchosen_prerequisite(&cards, &ids).is_none(),
                "{prerequisite}"
            );
        }
        Ok(())
    }

    /// Completes the whole-step turn `id`, then names the units `decide` starts (`turn/card`).
    fn complete_and_start(state: SessionState, id: &str) -> Res<Vec<String>> {
        let k = key(id, None, 1)?;
        let done = EngineEvent::TurnCompleted {
            turn_id: k.turn_id.clone(),
        };
        let commands = decide(&run(pass(state, &k)?, &[done])?);
        let started = commands.into_iter().filter_map(|c| {
            let EngineCommand::StartTurn { key, .. } = c else {
                return None;
            };
            Some(match key.card_id {
                Some(card) => format!("{}/{}", key.turn_id.0, card.0),
                None => key.turn_id.0,
            })
        });
        Ok(started.collect())
    }

    #[test]
    fn only_a_passed_spec_check_moves_on_to_the_cards_step() -> Res<()> {
        let spec = turn(
            "spec",
            1,
            json!({"check_by": "checker", "output_name": "spec"}),
        )?;
        let cards = turn(
            "plan",
            2,
            json!({"output_name": "cards", "output_kind": "Cards"}),
        )?;
        let state = sess(vec![spec.clone(), cards], &[])?;
        let (grants, hashes) = (ToolGrantSet::default(), BTreeMap::new());
        let ctx = CheckContext {
            step: &spec.step,
            checker_grants: &grants,
            declared_documents: &[],
            document_hashes: &hashes,
            yolo_enabled: true,
            locked_documents: &[],
            previous: None,
        };
        for (verdict, moves_on) in [("approved", true), ("rejected", false)] {
            let fail = |e| format!("{e:?}");
            let checking =
                step_check(&CheckPhase::START, CheckEvent::WritersFinished, &ctx).map_err(fail)?;
            let checked = CheckEvent::Checked {
                verdict: Some(FlowValue::Json(json!(verdict))),
                checked_at_utc_ms: 1,
            };
            let outcome = step_check(&checking.phase, checked, &ctx).map_err(fail)?;
            // The driver completes a checked step's turn only once its check passed.
            let passed = outcome.phase == CheckPhase::Passed;
            let started = if passed {
                complete_and_start(state.clone(), "spec")?
            } else {
                Vec::new()
            };
            assert_eq!(started == ["trn_plan"], moves_on, "{verdict}");
        }
        Ok(())
    }

    #[test]
    fn user_written_cards_skip_the_cards_step_and_start_wave_one() -> Res<()> {
        let step = |id: &str, i: u32, extra: serde_json::Value| {
            let mut def = json!({"id": id, "order_index": i, "title": id, "description": ""});
            if let (Some(d), Some(e)) = (def.as_object_mut(), extra.as_object()) {
                d.extend(e.clone());
            }
            def
        };
        let flow: FlowConfigFile = serde_json::from_value(json!({
            "schema_version": 1, "flow_id": "flw_t", "name": "T", "description": "",
            "is_template": false, "engine_class": "TurnRoundFlowEngine",
            "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
            "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
            "inputs": [], "loops": [], "agents": [], "connections": [],
            "turns": [step("spec", 1, json!({})),
                step("plan", 2, json!({"output_kind": "Cards", "skippable_when": "user_authored_cards"})),
                step("impl", 3, json!({"step_mode": "per_card_loop", "max_parallel_cards": 3}))],
        }))
        .map_err(|e| e.to_string())?;
        let req = CreateSessionRequest {
            cards_by: Some(CardsBy::User),
            ..CreateSessionRequest::default()
        };
        let skipped = skipped_step_ids(&flow, &req);
        let turns = (flow.turns.iter().filter(|s| !skipped.contains(&s.id)))
            .map(|s| PlannedTurn {
                turn_id: TurnId::new(format!("trn_{}", s.id)),
                step: s.clone(),
            })
            .collect();
        let written = [("A", vec![]), ("B", vec!["A"]), ("C", vec![])];
        let added: Vec<_> = written.iter().map(|(c, d)| engine_card(c, d)).collect();
        let started = complete_and_start(sess(turns, &added)?, "spec")?;
        let cards: Vec<SessionCard> = written
            .iter()
            .map(|(c, d)| backlog(c, d))
            .collect::<Res<_>>()?;
        let first = plan(&cards)?
            .waves
            .first()
            .map_or_default(|w| w.card_codes.clone());
        let want: Vec<String> = first.iter().map(|c| format!("trn_impl/crd_{c}")).collect();
        assert_eq!(
            (started, preselected_codes(&cards)),
            (want, strs(&["A", "C"]))
        );
        Ok(())
    }
}
