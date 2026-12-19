//! A session's appetite (FTR-SIZE): how much active work the user means it to take. Pure: the
//! minutes come from the flow's `FlowAppetitePolicy` (HC1), the card estimates and the active
//! seconds from the caller.
//!
//! - `Auto` takes the size the specification's first line names (`Size: Medium`).
//! - A plan is refused when its preselected cards' midpoints, together, go past
//!   `overflow_ratio` times the appetite. A card's midpoint is the middle of its
//!   `duration_secs` range; the integration after each card is left out, as in
//!   `estimate_session`. Cards with no estimate are not counted.
//! - Active work past the appetite itself is told to the user once; work goes on.

use flow_contracts::{
    AppetiteChoice, CardId, FlowAppetitePolicy, SessionEvent, session_runtime::CardEstimate,
};

const SECS_PER_MINUTE: f64 = 60.0;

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
/// case, Markdown heading marks, bold and backticks allowed, the size as a word
/// (`small`, `medium`, `large`) or a letter (`S`, `M`, `L`). Any other first line names none.
#[must_use]
pub fn parse_size_header(spec: &str) -> Option<AppetiteChoice> {
    let first = spec.lines().find(|line| !line.trim().is_empty())?;
    let unmarked: String = first
        .chars()
        .filter(|c| !matches!(c, '#' | '*' | '_' | '`'))
        .collect();
    let (key, value) = unmarked.split_once(':')?;
    if !key.trim().eq_ignore_ascii_case("size") {
        return None;
    }
    match value.trim().to_ascii_lowercase().as_str() {
        "s" | "small" => Some(AppetiteChoice::Small),
        "m" | "medium" => Some(AppetiteChoice::Medium),
        "l" | "large" => Some(AppetiteChoice::Large),
        _ => None,
    }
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
    /// after it. Empty otherwise.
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
    let mut planned_minutes = 0.0;
    let mut deferred_card_ids = Vec::new();
    for (id, estimate) in cards {
        let range = estimate.duration_secs;
        let midpoint = (range.min as f64 + range.max as f64) / 2.0 / SECS_PER_MINUTE;
        planned_minutes += midpoint;
        if planned_minutes > limit_minutes {
            deferred_card_ids.push(id.clone());
        }
    }
    Some(PlanFit {
        planned_minutes,
        appetite_minutes,
        limit_minutes,
        exceeds: planned_minutes > limit_minutes,
        deferred_card_ids,
    })
}

/// The event to log when active work has gone past the resolved appetite and the user was not
/// told yet (`already_warned` is the session's `appetite_warned`). Only an event: nothing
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
        let cases: [FitCase; 5] = [
            (&[(5_400, 5_400)], false, 0),                 // exactly 1.5x
            (&[(5_399, 5_403)], true, 1),                  // 1.5x and one second
            (&[(3_000, 3_600), (1_800, 2_400)], false, 0), // 55 + 35 = 90 minutes
            (&[(3_000, 3_600), (1_800, 2_402)], true, 1),  // the second card goes past
            (&[(6_000, 6_000), (60, 60)], true, 2),        // every card after the first over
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
