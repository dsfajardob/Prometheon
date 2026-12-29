//! Pure 5-run gated agent performance score, level tier, and tightest plan health engine.

use flow_contracts::{
    AgentLevelInfo, AgentLevelTier, AgentPerformanceRecord, PlanQuotaWindow, SampledMetric,
    TightestPlanHealth,
};

/// Minimum number of completed non-demo runs required before rate/median metrics are surfaced.
pub const MIN_RUNS_FOR_STATS: u32 = 5;

/// Minimal run record input for computing an agent's performance record.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentRunSample {
    pub is_demo: bool,
    pub succeeded: bool,
    pub duration_ms: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
}

struct LevelTierSpec {
    level: u32,
    title: &'static str,
    min_runs: u32,
    max_runs: Option<u32>,
    next_level_at_runs: Option<u32>,
}

const LEVEL_TIERS: [LevelTierSpec; 5] = [
    LevelTierSpec {
        level: 1,
        title: "Rookie",
        min_runs: 0,
        max_runs: Some(4),
        next_level_at_runs: Some(5),
    },
    LevelTierSpec {
        level: 2,
        title: "Regular",
        min_runs: 5,
        max_runs: Some(19),
        next_level_at_runs: Some(20),
    },
    LevelTierSpec {
        level: 3,
        title: "Seasoned",
        min_runs: 20,
        max_runs: Some(49),
        next_level_at_runs: Some(50),
    },
    LevelTierSpec {
        level: 4,
        title: "Veteran",
        min_runs: 50,
        max_runs: Some(99),
        next_level_at_runs: Some(100),
    },
    LevelTierSpec {
        level: 5,
        title: "Anchor",
        min_runs: 100,
        max_runs: None,
        next_level_at_runs: None,
    },
];

/// Returns the full transparent tier scale printed on the agent card back.
#[must_use]
pub fn agent_level_scale_tiers() -> Vec<AgentLevelTier> {
    LEVEL_TIERS
        .iter()
        .map(|spec| AgentLevelTier {
            level: spec.level,
            title: spec.title.to_owned(),
            min_runs: spec.min_runs,
            max_runs: spec.max_runs,
        })
        .collect()
}

/// Computes an agent's purely informational level tier from its completed non-demo run count.
#[must_use]
pub fn compute_agent_level(completed_real_runs: u32) -> AgentLevelInfo {
    let active = match completed_real_runs {
        0..=4 => &LEVEL_TIERS[0],
        5..=19 => &LEVEL_TIERS[1],
        20..=49 => &LEVEL_TIERS[2],
        50..=99 => &LEVEL_TIERS[3],
        100..=u32::MAX => &LEVEL_TIERS[4],
    };

    AgentLevelInfo {
        level: active.level,
        title: active.title.to_owned(),
        completed_real_runs,
        next_level_at_runs: active.next_level_at_runs,
        scale_tiers: agent_level_scale_tiers(),
    }
}

fn compute_median_metric(values: impl Iterator<Item = f64>) -> Option<SampledMetric> {
    let mut finite: Vec<f64> = values.filter(|v| v.is_finite()).collect();
    if finite.is_empty() {
        return None;
    }
    finite.sort_by(f64::total_cmp);

    let len = finite.len();
    let mid = len / 2;
    let value = if len % 2 == 1 {
        finite.get(mid).copied()?
    } else {
        let lower = finite.get(mid.saturating_sub(1)).copied()?;
        let upper = finite.get(mid).copied()?;
        f64::midpoint(lower, upper)
    };

    Some(SampledMetric {
        value,
        sample_count: u32::try_from(len).unwrap_or(u32::MAX),
    })
}

/// Computes an agent's performance record from raw run samples, excluding demo runs and gating
/// rate/median stats behind [`MIN_RUNS_FOR_STATS`] (5).
#[must_use]
pub fn compute_agent_performance_record(samples: &[AgentRunSample]) -> AgentPerformanceRecord {
    let excluded_demo_count = samples.iter().filter(|sample| sample.is_demo).count();
    let excluded_demo_runs = u32::try_from(excluded_demo_count).unwrap_or(u32::MAX);

    let real_samples: Vec<&AgentRunSample> =
        samples.iter().filter(|sample| !sample.is_demo).collect();
    let total_real_runs = u32::try_from(real_samples.len()).unwrap_or(u32::MAX);

    if total_real_runs < MIN_RUNS_FOR_STATS {
        return AgentPerformanceRecord {
            total_real_runs,
            excluded_demo_runs,
            threshold_met: false,
            min_runs_threshold: MIN_RUNS_FOR_STATS,
            success_rate_pct: None,
            median_duration_ms: None,
            median_total_tokens: None,
            median_cost_usd: None,
        };
    }

    let succeeded_count = real_samples
        .iter()
        .filter(|sample| sample.succeeded)
        .count();
    let success_rate_pct = Some(SampledMetric {
        value: (succeeded_count as f64 / real_samples.len() as f64) * 100.0,
        sample_count: total_real_runs,
    });

    let median_duration_ms = compute_median_metric(
        real_samples
            .iter()
            .filter_map(|sample| sample.duration_ms.map(|ms| ms as f64)),
    );
    let median_total_tokens = compute_median_metric(
        real_samples
            .iter()
            .filter_map(|sample| sample.total_tokens.map(|tokens| tokens as f64)),
    );
    let median_cost_usd =
        compute_median_metric(real_samples.iter().filter_map(|sample| sample.cost_usd));

    AgentPerformanceRecord {
        total_real_runs,
        excluded_demo_runs,
        threshold_met: true,
        min_runs_threshold: MIN_RUNS_FOR_STATS,
        success_rate_pct,
        median_duration_ms,
        median_total_tokens,
        median_cost_usd,
    }
}

fn non_empty_trimmed(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// Picks the quota window with the lowest finite `remaining_percent` (`0.0..=100.0`), or returns
/// `reported: false` when no live quota window is present.
#[must_use]
pub fn compute_tightest_plan_health(windows: &[PlanQuotaWindow]) -> TightestPlanHealth {
    let mut best: Option<(&PlanQuotaWindow, f64)> = None;

    for window in windows {
        if window.used_percent > 100 {
            continue;
        }
        let remaining = 100.0 - f64::from(window.used_percent);
        if !remaining.is_finite() || !(0.0..=100.0).contains(&remaining) {
            continue;
        }
        let should_replace = match best {
            None => true,
            Some((_, best_remaining)) => remaining.total_cmp(&best_remaining).is_lt(),
        };
        if should_replace {
            best = Some((window, remaining));
        }
    }

    match best {
        None => TightestPlanHealth {
            reported: false,
            window_label: None,
            remaining_percent: None,
            resets_at_label: None,
        },
        Some((window, remaining)) => TightestPlanHealth {
            reported: true,
            window_label: non_empty_trimmed(&window.label),
            remaining_percent: Some(remaining),
            resets_at_label: non_empty_trimmed(&window.reset_note),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn real_sample(
        succeeded: bool,
        duration_ms: Option<u64>,
        total_tokens: Option<u64>,
        cost_usd: Option<f64>,
    ) -> AgentRunSample {
        AgentRunSample {
            is_demo: false,
            succeeded,
            duration_ms,
            total_tokens,
            cost_usd,
        }
    }

    fn demo_sample() -> AgentRunSample {
        AgentRunSample {
            is_demo: true,
            succeeded: true,
            duration_ms: Some(1_200),
            total_tokens: Some(4_500),
            cost_usd: Some(0.12),
        }
    }

    #[test]
    fn level_tiers_match_transparent_scale_boundaries() {
        let cases = [
            (0, 1, "Rookie", Some(5)),
            (4, 1, "Rookie", Some(5)),
            (5, 2, "Regular", Some(20)),
            (19, 2, "Regular", Some(20)),
            (20, 3, "Seasoned", Some(50)),
            (49, 3, "Seasoned", Some(50)),
            (50, 4, "Veteran", Some(100)),
            (99, 4, "Veteran", Some(100)),
            (100, 5, "Anchor", None),
            (240, 5, "Anchor", None),
        ];

        for (runs, expected_level, expected_title, expected_next) in cases {
            let info = compute_agent_level(runs);
            assert_eq!(info.level, expected_level);
            assert_eq!(info.title, expected_title);
            assert_eq!(info.completed_real_runs, runs);
            assert_eq!(info.next_level_at_runs, expected_next);
            assert_eq!(info.scale_tiers.len(), 5);
            assert_eq!(info.scale_tiers[0].min_runs, 0);
            assert_eq!(info.scale_tiers[0].max_runs, Some(4));
            assert_eq!(info.scale_tiers[4].min_runs, 100);
            assert_eq!(info.scale_tiers[4].max_runs, None);
        }
    }

    #[test]
    fn demo_runs_are_excluded_and_four_real_runs_withhold_all_stats() {
        let mut samples = vec![
            real_sample(true, Some(1000), Some(100), Some(0.01)),
            real_sample(true, Some(2000), Some(200), Some(0.02)),
            real_sample(false, Some(3000), Some(300), Some(0.03)),
            real_sample(true, Some(4000), Some(400), Some(0.04)),
        ];
        for _ in 0..10 {
            samples.push(demo_sample());
        }

        let record = compute_agent_performance_record(&samples);
        assert_eq!(record.total_real_runs, 4);
        assert_eq!(record.excluded_demo_runs, 10);
        assert!(!record.threshold_met);
        assert_eq!(record.min_runs_threshold, 5);
        assert_eq!(record.success_rate_pct, None);
        assert_eq!(record.median_duration_ms, None);
        assert_eq!(record.median_total_tokens, None);
        assert_eq!(record.median_cost_usd, None);
    }

    #[test]
    fn five_real_runs_meet_threshold_and_compute_odd_medians() {
        let samples = vec![
            demo_sample(),
            real_sample(true, Some(5000), Some(900), Some(0.50)),
            real_sample(false, Some(1000), Some(100), Some(0.10)),
            real_sample(true, Some(3000), Some(500), Some(0.30)),
            real_sample(true, Some(4000), Some(700), Some(0.40)),
            real_sample(true, Some(2000), Some(300), Some(0.20)),
        ];

        let record = compute_agent_performance_record(&samples);
        assert_eq!(record.total_real_runs, 5);
        assert_eq!(record.excluded_demo_runs, 1);
        assert!(record.threshold_met);
        assert_eq!(
            record.success_rate_pct,
            Some(SampledMetric {
                value: 80.0,
                sample_count: 5,
            })
        );
        assert_eq!(
            record.median_duration_ms,
            Some(SampledMetric {
                value: 3000.0,
                sample_count: 5,
            })
        );
        assert_eq!(
            record.median_total_tokens,
            Some(SampledMetric {
                value: 500.0,
                sample_count: 5,
            })
        );
        assert_eq!(
            record.median_cost_usd,
            Some(SampledMetric {
                value: 0.30,
                sample_count: 5,
            })
        );
    }

    #[test]
    fn even_medians_and_partial_optional_metrics_track_exact_sample_counts() {
        let samples = vec![
            real_sample(true, Some(100), Some(10), None),
            real_sample(true, Some(400), None, Some(f64::NAN)),
            real_sample(false, Some(200), Some(20), None),
            real_sample(true, Some(300), Some(30), None),
            real_sample(false, Some(600), Some(40), None),
            real_sample(true, Some(500), None, Some(f64::INFINITY)),
        ];

        let record = compute_agent_performance_record(&samples);
        assert!(record.threshold_met);
        assert_eq!(record.total_real_runs, 6);
        // Sorted durations: [100, 200, 300, 400, 500, 600] -> (300 + 400) / 2 = 350.0
        assert_eq!(
            record.median_duration_ms,
            Some(SampledMetric {
                value: 350.0,
                sample_count: 6,
            })
        );
        // Sorted tokens: [10, 20, 30, 40] -> (20 + 30) / 2 = 25.0 (4 samples)
        assert_eq!(
            record.median_total_tokens,
            Some(SampledMetric {
                value: 25.0,
                sample_count: 4,
            })
        );
        // All cost_usd are None or non-finite -> None
        assert_eq!(record.median_cost_usd, None);
    }

    #[test]
    fn tightest_plan_health_never_fabricates_and_picks_lowest_remaining_window() {
        let empty = compute_tightest_plan_health(&[]);
        assert_eq!(
            empty,
            TightestPlanHealth {
                reported: false,
                window_label: None,
                remaining_percent: None,
                resets_at_label: None,
            }
        );

        let invalid_only = compute_tightest_plan_health(&[PlanQuotaWindow {
            label: "Corrupt".to_owned(),
            used_percent: 120,
            reset_note: "never".to_owned(),
        }]);
        assert!(!invalid_only.reported);
        assert_eq!(invalid_only.remaining_percent, None);

        let multi = compute_tightest_plan_health(&[
            PlanQuotaWindow {
                label: "Weekly Limit".to_owned(),
                used_percent: 45,
                reset_note: "resets in 4d".to_owned(),
            },
            PlanQuotaWindow {
                label: "Five Hour Limit".to_owned(),
                used_percent: 76,
                reset_note: "resets in 2h 15m".to_owned(),
            },
            PlanQuotaWindow {
                label: "Invalid".to_owned(),
                used_percent: 150,
                reset_note: "ignored".to_owned(),
            },
        ]);
        assert_eq!(
            multi,
            TightestPlanHealth {
                reported: true,
                window_label: Some("Five Hour Limit".to_owned()),
                remaining_percent: Some(24.0),
                resets_at_label: Some("resets in 2h 15m".to_owned()),
            }
        );
    }
}
