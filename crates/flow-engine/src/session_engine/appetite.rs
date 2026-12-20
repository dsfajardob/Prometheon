//! A session's appetite (FTR-SIZE): how much active work the user means it to take. Pure: the
//! minutes come from the flow's `FlowAppetitePolicy` (HC1), the card estimates and the active
//! seconds from the caller.
//!
//! - `Auto` takes the size the specification's first line names (`Size: Medium`).
//! - A plan is refused when its preselected cards' midpoints, together, go past
//!   `overflow_ratio` times the appetite. A card's midpoint is the middle of its
//!   `duration_secs` range; the integration after each card is left out, as in
//!   `estimate_session`. Cards with no estimate are not counted. The sum is kept in whole
//!   half-seconds (`min + max` of each card), so a plan exactly at the limit fits.
//! - Active work past the appetite itself is told to the user once; work goes on.

use flow_contracts::{
    AppetiteChoice, CardId, FlowAppetitePolicy, SessionEvent, session_runtime::CardEstimate,
};

/// A card's `min + max` seconds is twice its midpoint: the plan is summed in half-seconds.
const HALF_SECS_PER_MINUTE: u32 = 120;

/// The minutes a resolved appetite allows; `None` for `Auto`, which is not resolved yet.
#[must_use]
pub fn appetite_minutes(policy: &FlowAppetitePolicy, appetite: AppetiteChoice) -> Option<u32> {
    match appetite {
        AppetiteChoice::Auto => None,
        AppetiteChoice::Small => Some(policy.small_minutes),
        AppetiteChoice::Medium => Some(policy.medium_minutes),
        AppetiteChoice::Large => Some(policy.large_minutes),
    }
}

/// The size a specification's first non-empty line names: `Size: <size>`, the key in any
/// case, the size as a word (`small`, `medium`, `large`) or a letter (`S`, `M`, `L`), maybe
/// followed by a space, `(`, `.`, `,` or `;` and any text (`Size: Medium (about an hour)`,
/// `Size: Small.`). Markdown marks are
/// allowed around the line (leading `#`, `>`, `-`, `*`) and around the key and the value (`*`,
/// `_`, backticks), never inside a word. A leading byte order mark and a leading YAML front
/// matter block (`---` to `---`) are skipped. Any other first line names none.
#[must_use]
pub fn parse_size_header(spec: &str) -> Option<AppetiteChoice> {
    let spec = spec.strip_prefix('\u{feff}').unwrap_or(spec);
    let mut lines = spec.lines().peekable();
    if lines.peek().is_some_and(|line| line.trim_end() == "---") {
        lines.next();
        // An unclosed front matter block holds the whole text: it names no size.
        lines.find(|line| line.trim_end() == "---")?;
    }
    let first = lines.find(|line| !line.trim().is_empty())?;
    let line =
        first.trim_start_matches(|c: char| matches!(c, '#' | '>' | '-' | '*') || c.is_whitespace());
    let (key, value) = line.split_once(':')?;
    if !unmark(key).eq_ignore_ascii_case("size") {
        return None;
    }
    let word = unmark(value)
        .split(|c: char| c.is_whitespace() || matches!(c, '(' | '.' | ',' | ';'))
        .next()
        .map(unmark)?;
    match word.to_ascii_lowercase().as_str() {
        "s" | "small" => Some(AppetiteChoice::Small),
        "m" | "medium" => Some(AppetiteChoice::Medium),
        "l" | "large" => Some(AppetiteChoice::Large),
        _ => None,
    }
}

/// `text` without the spaces and the Markdown emphasis or code marks around it.
fn unmark(text: &str) -> &str {
    text.trim_matches(|c: char| matches!(c, '*' | '_' | '`') || c.is_whitespace())
}

/// The size the session is held to: the chosen one, or for `Auto` the one the specification
/// names. `None` while `Auto` has no specification with a size line.
#[must_use]
pub fn resolve_appetite(chosen: AppetiteChoice, spec: Option<&str>) -> Option<AppetiteChoice> {
    match chosen {
        AppetiteChoice::Auto => spec.and_then(parse_size_header),
        AppetiteChoice::Small | AppetiteChoice::Medium | AppetiteChoice::Large => Some(chosen),
    }
}

/// How the preselected cards compare with the appetite.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanFit {
    /// The cards' midpoints, together, in minutes.
    pub planned_minutes: f64,
    pub appetite_minutes: u32,
    /// `overflow_ratio` times the appetite: a plan above it is refused.
    pub limit_minutes: f64,
    pub exceeds: bool,
    /// When `exceeds`: the card that first goes past the limit, in pick order, and every card
    /// after it; the first card in pick order is never deferred. Empty otherwise.
    pub deferred_card_ids: Vec<CardId>,
}

/// Checks the preselected cards (`cards`, in pick order, each with its estimate) against the
/// resolved appetite; `None` while the appetite is `Auto`.
#[must_use]
pub fn check_plan_fit(
    policy: &FlowAppetitePolicy,
    appetite: AppetiteChoice,
    cards: &[(CardId, &CardEstimate)],
) -> Option<PlanFit> {
    let appetite_minutes = appetite_minutes(policy, appetite)?;
    let limit_minutes = policy.overflow_ratio * f64::from(appetite_minutes);
    // The limit in half-seconds, rounded to a whole one: the ratio is a decimal from the flow
    // file, and rounding drops the float error of the product (1.5 x 60 min = 10 800 exactly).
    // A float-to-int `as` saturates; a validated ratio is finite and at least 1.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let limit_half_secs = (limit_minutes * f64::from(HALF_SECS_PER_MINUTE)).round() as u64;
    let mut planned_half_secs: u64 = 0;
    let mut deferred_card_ids = Vec::new();
    for (index, (id, estimate)) in cards.iter().enumerate() {
        let range = estimate.duration_secs;
        planned_half_secs = planned_half_secs
            .saturating_add(range.min)
            .saturating_add(range.max);
        // The first card always stays: a plan of nothing is no plan.
        if index > 0 && planned_half_secs > limit_half_secs {
            deferred_card_ids.push(id.clone());
        }
    }
    #[allow(clippy::cast_precision_loss)]
    let planned_minutes = planned_half_secs as f64 / f64::from(HALF_SECS_PER_MINUTE);
    Some(PlanFit {
        planned_minutes,
        appetite_minutes,
        limit_minutes,
        exceeds: planned_half_secs > limit_half_secs,
        deferred_card_ids,
    })
}

/// The event to log when active work has gone past the resolved appetite and the user was not
/// told yet (`already_warned`: the session has an `appetite_warned_at_utc_ms`). Only an event: nothing
/// stops, and once logged it is never asked for again.
#[must_use]
pub fn appetite_overrun(
    policy: &FlowAppetitePolicy,
    resolved: Option<AppetiteChoice>,
    active_secs: u64,
    already_warned: bool,
) -> Option<SessionEvent> {
    if already_warned {
        return None;
    }
    let appetite = resolved?;
    let appetite_minutes = appetite_minutes(policy, appetite)?;
    (active_secs > u64::from(appetite_minutes) * 60).then_some(SessionEvent::AppetiteExceeded {
        appetite,
        appetite_minutes,
        active_secs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;
    /// Card duration ranges in seconds, whether the plan exceeds, how many cards are deferred.
    type FitCase = (&'static [(u64, u64)], bool, usize);

    fn estimate(min: u64, max: u64) -> Result<CardEstimate, serde_json::Error> {
        serde_json::from_value(serde_json::json!({
            "size": "M",
            "duration_secs": { "min": min, "max": max },
            "provenance": { "source": "history", "sample_count": 3 },
        }))
    }

    #[test]
    fn plan_fit_boundaries_around_the_overflow_ratio() -> TestResult {
        let policy = FlowAppetitePolicy::default();
        // Medium: 60 minutes, limit 90. Midpoints in seconds: (min + max) / 2.
        let cases: [FitCase; 7] = [
            (&[(5_400, 5_400)], false, 0),                 // exactly 1.5x
            (&[(5_399, 5_403)], true, 0),                  // 1.5x and one second, first card stays
            (&[(3_000, 3_600), (1_800, 2_400)], false, 0), // 55 + 35 = 90 minutes
            (&[(3_000, 3_600), (1_800, 2_402)], true, 1),  // the second card goes past
            (&[(6_000, 6_000), (60, 60)], true, 1),        // the first card stays, the rest go
            // Midpoints 8 + 3849 + 1543 = 5400 s: summed as float minutes this was 90.000...01.
            (&[(8, 8), (3_849, 3_849), (1_543, 1_543)], false, 0),
            (&[(8, 8), (3_849, 3_849), (1_543, 1_545)], true, 1), // one second more
        ];
        for (ranges, exceeds, deferred) in cases {
            let estimates = ranges
                .iter()
                .map(|&(min, max)| estimate(min, max))
                .collect::<Result<Vec<_>, _>>()?;
            let cards: Vec<_> = estimates
                .iter()
                .enumerate()
                .map(|(i, e)| (CardId::new(format!("crd_{i}")), e))
                .collect();
            let fit = check_plan_fit(&policy, AppetiteChoice::Medium, &cards).ok_or("fit")?;
            assert_eq!(
                (fit.exceeds, fit.deferred_card_ids.len()),
                (exceeds, deferred),
                "{ranges:?}"
            );
            assert!((fit.limit_minutes - 90.0).abs() < f64::EPSILON);
        }
        assert_eq!(check_plan_fit(&policy, AppetiteChoice::Auto, &[]), None);
        // Small: 15 minutes, limit 22.5. A 30-minute card alone goes past and still stays.
        let long = estimate(1_800, 1_800)?;
        let one = [(CardId::new("crd_a"), &long)];
        let fit = check_plan_fit(&policy, AppetiteChoice::Small, &one).ok_or("fit")?;
        assert!(fit.exceeds && fit.deferred_card_ids.is_empty());
        let two = [(CardId::new("crd_a"), &long), (CardId::new("crd_b"), &long)];
        let fit = check_plan_fit(&policy, AppetiteChoice::Small, &two).ok_or("fit")?;
        assert!(fit.exceeds);
        assert_eq!(fit.deferred_card_ids, vec![CardId::new("crd_b")]);
        Ok(())
    }

    #[test]
    fn auto_resolves_from_the_first_line_size_header() {
        let cases = [
            ("Size: Medium\n# Spec", Some(AppetiteChoice::Medium)),
            ("\n  **Size:** small\nbody", Some(AppetiteChoice::Small)),
            ("## size: `L`", Some(AppetiteChoice::Large)),
            ("# Spec\nSize: Large", None),
            ("Size: huge", None),
            ("Sizes: M", None),
            ("", None),
            ("Size: s_m_a_l_l", None),
            ("Size: XL", None),
            ("Size: small-ish", None),
            ("Size: Medium (about an hour)", Some(AppetiteChoice::Medium)),
            ("Size: Small.", Some(AppetiteChoice::Small)),
            ("Size: Medium, maybe Large", Some(AppetiteChoice::Medium)),
            ("Size: **Large**(long)", Some(AppetiteChoice::Large)),
            ("> - __Size__: _s_ for now", Some(AppetiteChoice::Small)),
            ("\u{feff}Size: L", Some(AppetiteChoice::Large)),
            (
                "---\ntitle: x\n---\n\nSize: Small\n",
                Some(AppetiteChoice::Small),
            ),
            (
                "\u{feff}---\nsize: large\n---\nSize: M",
                Some(AppetiteChoice::Medium),
            ),
            ("---\ntitle: x\nSize: L", None), // unclosed front matter
        ];
        for (spec, want) in cases {
            assert_eq!(
                resolve_appetite(AppetiteChoice::Auto, Some(spec)),
                want,
                "{spec:?}"
            );
        }
        let chosen = resolve_appetite(AppetiteChoice::Small, Some("Size: Large"));
        assert_eq!(chosen, Some(AppetiteChoice::Small));
        assert_eq!(resolve_appetite(AppetiteChoice::Auto, None), None);
    }

    #[test]
    fn overrun_is_told_once_and_never_stops_work() {
        let policy = FlowAppetitePolicy::default();
        let small = Some(AppetiteChoice::Small); // 15 minutes
        let cases = [
            (small, 900, false, false), // exactly the appetite
            (small, 901, false, true),
            (small, 901, true, false), // already told
            (None, 100_000, false, false),
            (Some(AppetiteChoice::Auto), 100_000, false, false),
        ];
        for (resolved, secs, warned, told) in cases {
            let event = appetite_overrun(&policy, resolved, secs, warned);
            assert_eq!(event.is_some(), told, "{resolved:?} {secs} {warned}");
        }
        let event = appetite_overrun(&policy, small, 901, false);
        assert_eq!(
            event,
            Some(SessionEvent::AppetiteExceeded {
                appetite: AppetiteChoice::Small,
                appetite_minutes: 15,
                active_secs: 901,
            })
        );
    }

    #[test]
    fn the_policy_is_flow_data_with_no_role_in_code() -> TestResult {
        // HC1: the minutes and the ratio come from the flow file; no agent or role is named.
        let custom: FlowAppetitePolicy = serde_json::from_str(
            r#"{"small_minutes":10,"medium_minutes":20,"large_minutes":30,"overflow_ratio":2}"#,
        )?;
        let card = estimate(2_400, 2_400)?; // 40 minutes
        let cards = [(CardId::new("crd_1"), &card)];
        let fit = check_plan_fit(&custom, AppetiteChoice::Medium, &cards).ok_or("fit")?;
        assert!(!fit.exceeds);
        let default = check_plan_fit(
            &FlowAppetitePolicy::default(),
            AppetiteChoice::Small,
            &cards,
        );
        assert!(default.ok_or("fit")?.exceeds);
        // A key left out takes its default; the policy is then checked whole.
        let partial: FlowAppetitePolicy = serde_json::from_str(r#"{"large_minutes":480}"#)?;
        let want = FlowAppetitePolicy {
            large_minutes: 480,
            ..FlowAppetitePolicy::default()
        };
        assert_eq!(partial, want);
        let refused = serde_json::from_str::<FlowAppetitePolicy>(r#"{"small_minutes":500}"#);
        let message = refused.err().ok_or("refused")?.to_string();
        assert!(message.contains("appetite"), "{message}");
        for bad in [
            r#"{"small_minutes":0,"medium_minutes":20,"large_minutes":30,"overflow_ratio":2}"#,
            r#"{"small_minutes":20,"medium_minutes":20,"large_minutes":30,"overflow_ratio":2}"#,
            r#"{"small_minutes":10,"medium_minutes":20,"large_minutes":30,"overflow_ratio":0.9}"#,
        ] {
            assert!(
                serde_json::from_str::<FlowAppetitePolicy>(bad).is_err(),
                "{bad}"
            );
        }
        let source = include_str!("appetite.rs");
        let code = source.split("#[cfg(test)]").next().ok_or("code")?;
        for name in ["agt_", "tpl_", "\"pm", "manager", "role"] {
            assert!(!code.to_ascii_lowercase().contains(name), "{name}");
        }
        Ok(())
    }
}
