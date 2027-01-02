//! Estimates of cards and sessions as labelled ranges with their provenance (FTR-ESTIMATE,
//! CON-005). Pure: the caller passes this workspace's history, the harness file's
//! `estimate_defaults` and model price, and the clock.
//!
//! - A card's active work is the union of its runs' spans minus gate waits and pauses
//!   ([`merge_overlapping_intervals`]): two runs of one card at the same time count once.
//! - A history range is the interquartile range, Q1 to Q3, of 3 or more Done cards of the same
//!   size. Quartiles use linear interpolation between closest ranks: the value at position
//!   `p * (n - 1)` of the sorted samples (numpy's default method).
//! - History is looked for in four tiers, the first with 3 samples wins: the same session, the
//!   same project, the same flow, the same agent. Within a tier, the card's model narrows the
//!   samples when 3 of them share it. With no tier, the harness's `estimate_defaults` give a
//!   rough estimate; with no defaults either, the card has no estimate.
//! - A history estimate never borrows default tokens: when a run reported no usage, its tokens
//!   and cost are missing and the runs are named.
//! - API-equivalent USD exists only when the model has a `price_per_mtok` in its harness file
//!   (the shipped list price, or the user's own); otherwise `usd_missing` says why. History is priced at
//!   each sample's measured split (input, cache reads at the cached input price, output). The
//!   harness's `cache_read_ratio` prices default ranges only; those do not split input from
//!   output, so their cost range covers any split.

use std::{collections::BTreeMap, num::NonZeroU32};

use flow_contracts::{
    AgentId, CardId, CardSize, FlowId, HarnessId, ModelPrice, ProjectId, RunId, SessionId,
    catalog::{EstimateRange, HarnessEstimateDefaults, SizeEstimateDefault},
    session_runtime::{
        CardEstimate, EstimateProvenance, PreRunEstimateResponse, SessionEstimate, UsdMissing,
        UsdRange,
    },
};

/// Fewer Done samples than this fall to the next tier.
const MIN_SAMPLES: usize = 3;
const TOKENS_PER_MTOK: f64 = 1_000_000.0;

/// A span of time in UTC milliseconds, `start_ms` included, `end_ms` excluded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start_ms: i64,
    pub end_ms: i64,
}

/// Milliseconds of active work in `runs` (the spans of every run of one card), overlapping
/// runs counted once, minus the time inside `excluded` (gate waits and pauses).
#[must_use]
pub fn merge_overlapping_intervals(runs: &[Span], excluded: &[Span]) -> u64 {
    let skipped = union(excluded);
    union(runs)
        .iter()
        .map(|span| {
            let overlap = skipped.iter().fold(0_i64, |sum, gap| {
                let inside = span
                    .end_ms
                    .min(gap.end_ms)
                    .saturating_sub(span.start_ms.max(gap.start_ms));
                sum.saturating_add(inside.max(0))
            });
            let active = span
                .end_ms
                .saturating_sub(span.start_ms)
                .saturating_sub(overlap);
            u64::try_from(active).unwrap_or(0)
        })
        .fold(0_u64, u64::saturating_add)
}

/// The spans sorted and merged where they overlap or touch; empty spans dropped.
fn union(spans: &[Span]) -> Vec<Span> {
    let mut sorted: Vec<Span> = spans
        .iter()
        .copied()
        .filter(|span| span.end_ms > span.start_ms)
        .collect();
    sorted.sort_by_key(|span| span.start_ms);
    let mut merged: Vec<Span> = Vec::with_capacity(sorted.len());
    for span in sorted {
        match merged.last_mut() {
            Some(last) if span.start_ms <= last.end_ms => {
                last.end_ms = last.end_ms.max(span.end_ms);
            }
            Some(_) | None => merged.push(span),
        }
    }
    merged
}

/// Q1 and Q3 by linear interpolation, or `None` below [`MIN_SAMPLES`] values.
fn quartiles(mut values: Vec<f64>) -> Option<(f64, f64)> {
    if values.len() < MIN_SAMPLES {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let at = |p: f64| -> Option<f64> {
        let position = p * (values.len() - 1) as f64;
        let lower = *values.get(position.floor() as usize)?;
        let upper = *values.get(position.ceil() as usize)?;
        Some(lower + (upper - lower) * position.fract())
    };
    Some((at(0.25)?, at(0.75)?))
}

/// Q1 to Q3 of `values`, rounded; `None` with fewer than 3 values.
#[must_use]
pub fn interquartile_range(values: &[u64]) -> Option<EstimateRange> {
    let (q1, q3) = quartiles(values.iter().map(|&value| value as f64).collect())?;
    Some(EstimateRange {
        min: q1.round() as u64,
        max: q3.round() as u64,
    })
}

/// What one Done card of this workspace took.
#[derive(Clone, Debug, PartialEq)]
pub struct DoneCardSample {
    pub session_id: SessionId,
    pub project_id: Option<ProjectId>,
    pub flow_id: Option<FlowId>,
    pub agent_id: Option<AgentId>,
    pub model: Option<String>,
    pub size: CardSize,
    /// [`merge_overlapping_intervals`] of its runs.
    pub active_ms: u64,
    /// Input tokens not read from the provider's cache (cache reads are `cache_read_tokens`),
    /// as on the TypeScript side.
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    /// Runs whose CLI reported no token usage: the tokens above are incomplete.
    pub runs_missing_usage: Vec<RunId>,
}

/// The card to estimate, and what its harness definition file says.
#[derive(Clone, Copy, Debug)]
pub struct CardContext<'a> {
    /// `None` before a session exists (the new-session estimate).
    pub session_id: Option<&'a SessionId>,
    pub project_id: Option<&'a ProjectId>,
    pub flow_id: Option<&'a FlowId>,
    pub agent_id: Option<&'a AgentId>,
    pub model: Option<&'a str>,
    pub size: CardSize,
    /// The harness and its `estimate_defaults`, when its file has them.
    pub defaults: Option<(&'a HarnessId, &'a HarnessEstimateDefaults)>,
    /// `price_per_mtok` of the card's model in its harness file.
    pub price: Option<ModelPrice>,
}

/// The card's estimate: history of the first tier with 3 Done samples of its size, else its
/// harness's defaults (rough), else `None` (the card is unestimated).
#[must_use]
pub fn estimate_card(card: &CardContext<'_>, history: &[DoneCardSample]) -> Option<CardEstimate> {
    let tiers: [&dyn Fn(&DoneCardSample) -> bool; 4] = [
        &|sample| card.session_id.is_some() && Some(&sample.session_id) == card.session_id,
        &|sample| card.project_id.is_some() && sample.project_id.as_ref() == card.project_id,
        &|sample| card.flow_id.is_some() && sample.flow_id.as_ref() == card.flow_id,
        &|sample| card.agent_id.is_some() && sample.agent_id.as_ref() == card.agent_id,
    ];
    for in_tier in tiers {
        let sized: Vec<&DoneCardSample> = history
            .iter()
            .filter(|sample| sample.size == card.size && in_tier(sample))
            .collect();
        let same_model: Vec<&DoneCardSample> = sized
            .iter()
            .copied()
            .filter(|sample| card.model.is_some() && sample.model.as_deref() == card.model)
            .collect();
        if same_model.len() >= MIN_SAMPLES {
            return from_history(card, &same_model, card.model.map(str::to_owned));
        }
        if sized.len() >= MIN_SAMPLES {
            return from_history(card, &sized, None);
        }
    }
    let (harness_id, defaults) = card.defaults?;
    Some(from_defaults(card, harness_id, defaults))
}

/// What one Done card cost at `price`, at its measured split of tokens.
fn sample_usd(sample: &DoneCardSample, price: ModelPrice) -> f64 {
    let cached = price.cached_input.unwrap_or(price.input);
    (sample.input_tokens as f64 * price.input
        + sample.cache_read_tokens as f64 * cached
        + sample.output_tokens as f64 * price.output)
        / TOKENS_PER_MTOK
}

fn no_price(card: &CardContext<'_>) -> UsdMissing {
    UsdMissing::NoPrice {
        model: card.model.map(str::to_owned),
    }
}

fn from_history(
    card: &CardContext<'_>,
    samples: &[&DoneCardSample],
    model: Option<String>,
) -> Option<CardEstimate> {
    let (q1, q3) = quartiles(
        samples
            .iter()
            .map(|sample| sample.active_ms as f64 / 1000.0)
            .collect(),
    )?;
    let missing: Vec<RunId> = samples
        .iter()
        .flat_map(|sample| sample.runs_missing_usage.iter().cloned())
        .collect();
    let (tokens, usd_range, usd_missing) = if missing.is_empty() {
        let totals: Vec<u64> = samples
            .iter()
            .map(|sample| {
                sample
                    .input_tokens
                    .saturating_add(sample.output_tokens)
                    .saturating_add(sample.cache_read_tokens)
            })
            .collect();
        match card.price {
            Some(price) => {
                let costs = samples
                    .iter()
                    .map(|sample| sample_usd(sample, price))
                    .collect();
                let range = quartiles(costs).map(|(min, max)| UsdRange { min, max });
                (interquartile_range(&totals), range, None)
            }
            None => (interquartile_range(&totals), None, Some(no_price(card))),
        }
    } else {
        (
            None,
            None,
            Some(UsdMissing::UsageMissing { run_ids: missing }),
        )
    };
    Some(CardEstimate {
        size: card.size,
        duration_secs: EstimateRange {
            min: q1.round() as u64,
            max: q3.round() as u64,
        },
        tokens,
        usd: usd_range,
        usd_missing,
        provenance: EstimateProvenance::History {
            sample_count: u32::try_from(samples.len()).unwrap_or(u32::MAX),
            model,
        },
    })
}

fn from_defaults(
    card: &CardContext<'_>,
    harness_id: &HarnessId,
    defaults: &HarnessEstimateDefaults,
) -> CardEstimate {
    let size: SizeEstimateDefault = match card.size {
        CardSize::S => defaults.s,
        CardSize::M => defaults.m,
        CardSize::L => defaults.l,
    };
    let (usd_range, usd_missing) = match card.price {
        Some(price) => {
            let ratio = defaults.cache_read_ratio;
            let cached = price.cached_input.unwrap_or(price.input);
            let input_rate = ((1.0 - ratio) * price.input + ratio * cached) / TOKENS_PER_MTOK;
            let output_rate = price.output / TOKENS_PER_MTOK;
            let range = UsdRange {
                min: size.tokens.min as f64 * input_rate.min(output_rate),
                max: size.tokens.max as f64 * input_rate.max(output_rate),
            };
            (Some(range), None)
        }
        None => (None, Some(no_price(card))),
    };
    CardEstimate {
        size: card.size,
        duration_secs: size.duration_secs,
        tokens: Some(size.tokens),
        usd: usd_range,
        usd_missing,
        provenance: EstimateProvenance::HarnessDefaults {
            harness_id: harness_id.clone(),
        },
    }
}

/// The estimate shown before a session has cards: one card of each size, S first, sizes with
/// no estimate left out.
#[must_use]
pub fn pre_run_estimate(
    card: &CardContext<'_>,
    history: &[DoneCardSample],
) -> PreRunEstimateResponse {
    let sizes = [CardSize::S, CardSize::M, CardSize::L]
        .into_iter()
        .filter_map(|size| estimate_card(&CardContext { size, ..*card }, history))
        .collect();
    PreRunEstimateResponse {
        sizes,
        appetite_policy: None,
    }
}

/// The session's cards still to do (`waves`: card ids of each plan wave in pick order). Inside
/// a wave at most `max_parallel_cards` run at once and each card starts in the first free slot;
/// min and max are simulated apart. The waves run one after another, so the duration is
/// pessimistic: an upper bound, as a card of the next wave may in fact start before its wave's
/// slowest card is done. The harness defaults' `integration` is left out. Cards missing from
/// `cards` are unestimated and left out of the totals.
#[must_use]
pub fn estimate_session(
    waves: &[Vec<CardId>],
    cards: &BTreeMap<CardId, CardEstimate>,
    max_parallel_cards: NonZeroU32,
    now_utc_ms: i64,
) -> SessionEstimate {
    let slots = usize::try_from(max_parallel_cards.get()).unwrap_or(usize::MAX);
    let mut duration_secs = EstimateRange { min: 0, max: 0 };
    let mut tokens = Some(EstimateRange { min: 0, max: 0 });
    let mut usd_total = Some(UsdRange { min: 0.0, max: 0.0 });
    let mut estimated = BTreeMap::new();
    let mut unestimated_card_ids = Vec::new();
    for wave in waves {
        let (mut mins, mut maxs) = (Vec::new(), Vec::new());
        for id in wave {
            let Some(estimate) = cards.get(id) else {
                unestimated_card_ids.push(id.clone());
                continue;
            };
            mins.push(estimate.duration_secs.min);
            maxs.push(estimate.duration_secs.max);
            tokens = tokens
                .zip(estimate.tokens)
                .map(|(sum, card)| EstimateRange {
                    min: sum.min.saturating_add(card.min),
                    max: sum.max.saturating_add(card.max),
                });
            usd_total = usd_total.zip(estimate.usd).map(|(sum, card)| UsdRange {
                min: sum.min + card.min,
                max: sum.max + card.max,
            });
            estimated.insert(id.clone(), estimate.clone());
        }
        duration_secs.min = duration_secs.min.saturating_add(wave_secs(&mins, slots));
        duration_secs.max = duration_secs.max.saturating_add(wave_secs(&maxs, slots));
    }
    SessionEstimate {
        duration_secs,
        tokens,
        usd: usd_total,
        cards: estimated,
        unestimated_card_ids,
        computed_at_utc_ms: now_utc_ms,
    }
}

/// How long one wave takes with `slots` cards at once, each card in the first free slot.
fn wave_secs(durations: &[u64], slots: usize) -> u64 {
    let mut free_at = vec![0_u64; slots.min(durations.len())];
    for &duration in durations {
        if let Some(slot) = free_at.iter_mut().min() {
            *slot = slot.saturating_add(duration);
        }
    }
    free_at.into_iter().max().unwrap_or(0)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn sample(session: &str, project: &str, flow: &str, agent: &str, secs: u64) -> DoneCardSample {
        DoneCardSample {
            session_id: SessionId::new(session),
            project_id: Some(ProjectId::new(project)),
            flow_id: Some(FlowId::new(flow)),
            agent_id: Some(AgentId::new(agent)),
            model: Some("m-1".to_owned()),
            size: CardSize::M,
            active_ms: secs * 1000,
            input_tokens: 1_000_000,
            output_tokens: 0,
            cache_read_tokens: 0,
            runs_missing_usage: Vec::new(),
        }
    }

    fn defaults() -> HarnessEstimateDefaults {
        let size = |secs, tokens| SizeEstimateDefault {
            duration_secs: EstimateRange {
                min: secs,
                max: secs * 2,
            },
            tokens: EstimateRange {
                min: tokens,
                max: tokens * 2,
            },
        };
        HarnessEstimateDefaults {
            s: size(60, 1_000_000),
            m: size(600, 2_000_000),
            l: size(3600, 4_000_000),
            integration: size(60, 1_000),
            cache_read_ratio: 0.95,
        }
    }

    const PRICE: ModelPrice = ModelPrice {
        input: 3.0,
        output: 15.0,
        cached_input: Some(0.3),
        source: None,
        effective_date: None,
    };

    fn context<'a>(
        ids: &'a (SessionId, ProjectId, FlowId, AgentId, HarnessId),
        defaults: &'a HarnessEstimateDefaults,
    ) -> CardContext<'a> {
        CardContext {
            session_id: Some(&ids.0),
            project_id: Some(&ids.1),
            flow_id: Some(&ids.2),
            agent_id: Some(&ids.3),
            model: Some("m-1"),
            size: CardSize::M,
            defaults: Some((&ids.4, defaults)),
            price: None,
        }
    }

    fn ids() -> (SessionId, ProjectId, FlowId, AgentId, HarnessId) {
        (
            SessionId::new("ses_1"),
            ProjectId::new("prj_1"),
            FlowId::new("flw_1"),
            AgentId::new("agt_1"),
            HarnessId::new("claude"),
        )
    }

    #[test]
    fn intervals_merge_once_without_waits_and_quartiles_need_three_samples() {
        let span = |start_ms, end_ms| Span { start_ms, end_ms };
        let runs = [span(0, 100), span(50, 150), span(300, 400)];
        assert_eq!(merge_overlapping_intervals(&runs, &[]), 250);
        assert_eq!(
            merge_overlapping_intervals(&runs, &[span(120, 320), span(130, 140)]),
            200
        );
        for (values, expected) in [
            (vec![10, 20], None),
            (vec![10, 20, 30], Some((15, 25))),
            (vec![40, 10, 30, 20], Some((18, 33))),
        ] {
            let range = interquartile_range(&values).map(|r| (r.min, r.max));
            assert_eq!(range, expected, "{values:?}");
        }
    }

    #[test]
    fn card_estimates_fall_through_four_tiers_then_rough_defaults() {
        let ids = ids();
        let defaults = defaults();
        let card = context(&ids, &defaults);
        let n_in = |n: u64, s: &str, p: &str, f: &str, a: &str| {
            (0..n)
                .map(|i| sample(s, p, f, a, 100 + i * 10))
                .collect::<Vec<_>>()
        };
        let mut two_in_session = n_in(2, "ses_1", "prj_x", "flw_x", "agt_x");
        two_in_session.extend(n_in(3, "ses_x", "prj_1", "flw_x", "agt_x"));
        for (history, expected) in [
            (n_in(4, "ses_1", "prj_x", "flw_x", "agt_x"), Some(4)),
            (two_in_session, Some(3)),
            (n_in(5, "ses_x", "prj_x", "flw_1", "agt_x"), Some(5)),
            (n_in(6, "ses_x", "prj_x", "flw_x", "agt_1"), Some(6)),
            (n_in(9, "ses_x", "prj_x", "flw_x", "agt_x"), None),
        ] {
            let estimate = estimate_card(&card, &history).unwrap();
            match expected {
                Some(count) => assert_eq!(
                    estimate.provenance,
                    EstimateProvenance::History {
                        sample_count: count,
                        model: Some("m-1".to_owned())
                    }
                ),
                None => assert_eq!(
                    estimate.provenance,
                    EstimateProvenance::HarnessDefaults {
                        harness_id: HarnessId::new("claude")
                    }
                ),
            }
        }
        assert!(
            estimate_card(
                &CardContext {
                    defaults: None,
                    ..card
                },
                &[]
            )
            .is_none()
        );
    }

    #[test]
    fn session_waves_honour_max_parallel_cards() {
        let card = |secs, tokens: Option<u64>| CardEstimate {
            size: CardSize::M,
            duration_secs: EstimateRange {
                min: secs,
                max: secs * 2,
            },
            tokens: tokens.map(|t| EstimateRange { min: t, max: t }),
            usd: None,
            usd_missing: None,
            provenance: EstimateProvenance::History {
                sample_count: 3,
                model: None,
            },
        };
        let id = |n: &str| CardId::new(n);
        let cards: BTreeMap<CardId, CardEstimate> = [
            (id("a"), card(100, Some(10))),
            (id("b"), card(100, Some(10))),
            (id("c"), card(100, Some(10))),
            (id("d"), card(50, None)),
        ]
        .into();
        let waves = vec![vec![id("a"), id("b"), id("c"), id("x")], vec![id("d")]];
        for (parallel, expected_min) in [(1, 350), (2, 250), (3, 150), (8, 150)] {
            let estimate = estimate_session(&waves, &cards, NonZeroU32::new(parallel).unwrap(), 7);
            assert_eq!(
                (estimate.duration_secs.min, estimate.duration_secs.max),
                (expected_min, expected_min * 2),
                "{parallel}"
            );
            assert_eq!(estimate.unestimated_card_ids, vec![id("x")]);
            assert_eq!(
                (estimate.tokens, estimate.usd, estimate.computed_at_utc_ms),
                (None, None, 7)
            );
        }
    }

    #[test]
    fn pre_run_lists_each_size_from_defaults() {
        let ids = ids();
        let defaults = defaults();
        // No session exists yet.
        let card = CardContext {
            session_id: None,
            ..context(&ids, &defaults)
        };
        let sizes = pre_run_estimate(&card, &[]).sizes;
        let got: Vec<(CardSize, u64)> = sizes
            .iter()
            .map(|e| (e.size, e.duration_secs.min))
            .collect();
        assert_eq!(
            got,
            vec![(CardSize::S, 60), (CardSize::M, 600), (CardSize::L, 3600)]
        );
        assert!(
            pre_run_estimate(
                &CardContext {
                    defaults: None,
                    ..card
                },
                &[]
            )
            .sizes
            .is_empty()
        );
    }

    #[test]
    fn usd_prices_cache_reads_and_names_what_is_missing() {
        let ids = ids();
        let defaults = defaults();
        let priced = CardContext {
            price: Some(PRICE),
            ..context(&ids, &defaults)
        };
        let history: Vec<DoneCardSample> = (0..3)
            .map(|i| sample("ses_1", "p", "f", "a", 100 + i))
            .collect();
        // History is priced at its measured split: 1M uncached input tokens at $3.
        let usd = estimate_card(&priced, &history).unwrap().usd.unwrap();
        assert!(
            (usd.min - 3.0).abs() < 1e-9 && (usd.max - 3.0).abs() < 1e-9,
            "{usd:?}"
        );
        // Defaults: 95% cache reads, 0.05 * $3 + 0.95 * $0.30 per million input tokens.
        let rough = estimate_card(&priced, &[]).unwrap().usd.unwrap();
        assert!(
            (rough.min - 0.87).abs() < 1e-9 && (rough.max - 60.0).abs() < 1e-9,
            "{rough:?}"
        );
        let unpriced = estimate_card(&context(&ids, &defaults), &history).unwrap();
        assert_eq!(
            unpriced.usd_missing,
            Some(UsdMissing::NoPrice {
                model: Some("m-1".to_owned())
            })
        );
        let mut no_usage = history;
        no_usage[1].runs_missing_usage.push(RunId::new("run_7"));
        let forecast = estimate_card(&priced, &no_usage).unwrap();
        assert_eq!((forecast.tokens, forecast.usd), (None, None));
        assert_eq!(
            forecast.usd_missing,
            Some(UsdMissing::UsageMissing {
                run_ids: vec![RunId::new("run_7")]
            })
        );
    }
}
