//! Pure Prompt Lab rules (FTR-LAB): the preflight the user confirms, the strictly sequential
//! execution plan, the candidate agent of a variant and the blind A/B judge prompt.
//!
//! No I/O, no clock and no randomness: the same inputs always give the same preflight, plan and
//! judge prompt. Tokens and cost are estimates from catalog prices and the target's past runs.

use std::collections::BTreeMap;

use flow_contracts::{
    AgentProfile, AgentRuntimeConfig, AgentUiMetadata, Blake3Hash, HarnessId, JudgeOutcome, LabArm,
    LabCaseId, LabCaseInput, LabExperiment, LabExperimentId, LabLimitKind, LabPlannedRun,
    LabPreflight, LabRunRef, LabRunsPerPlan, LabScoring, PromptTarget, PromptVariant, TokenUsage,
};

use crate::{HarnessCatalogView, collect_secret_pattern_hits, estimate_token_count};

/// Why a lab experiment, plan or variant cannot go ahead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LabRefusal {
    /// The experiment would pass these limits; nothing runs.
    OverLimits { limits: Vec<LabLimitKind> },
    /// The confirmed hash is not the hash of the experiment as it stands now.
    StalePreflight,
    /// The agent is not a CLI agent with prompts, or the judge agent was not given.
    NotPromptAgent,
    /// A model or effort id that starts with `-` or holds whitespace.
    UnsafeModel,
    /// A variant field holds a value the shared secret patterns flag.
    Secret { field: String, pattern: String },
}

/// Everything the preflight reads. Agents and catalog are passed in; nothing is looked up.
#[derive(Clone, Copy, Debug)]
pub struct LabPreflightInput<'a> {
    pub experiment: &'a LabExperiment,
    /// The saved definition revision the baseline runs.
    pub baseline_revision: u32,
    /// The saved agent behind the target (for a flow node task, the node's agent).
    pub target_agent: &'a AgentProfile,
    /// Required when the scoring is a blind judge.
    pub judge_agent: Option<&'a AgentProfile>,
    /// The merged harness catalogs, with prices.
    pub catalogs: &'a BTreeMap<HarnessId, HarnessCatalogView>,
    /// The plan each CLI reports, by harness.
    pub plan_labels: &'a BTreeMap<HarnessId, String>,
    /// Token usage of the target's past runs.
    pub past_runs: &'a [TokenUsage],
}

/// One step of an execution plan. Steps run one after the other, never two at once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LabPlanStep {
    Cell(LabPlannedRun),
    /// A blind judge run comparing the baseline with one variant on one case.
    Judge {
        case_id: LabCaseId,
        compared: [LabArm; 2],
    },
}

/// A judge prompt with the arms behind `A` and `B`, which the prompt itself never shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlindJudgePrompt {
    pub prompt: String,
    /// `order[0]` is shown as `A`, `order[1]` as `B`.
    pub order: [LabArm; 2],
}

fn cli_runtime(agent: &AgentProfile) -> Option<(&HarnessId, &str)> {
    match &agent.runtime {
        AgentRuntimeConfig::CliHarness {
            provider, model, ..
        } => Some((provider, model.as_str())),
        AgentRuntimeConfig::CustomProgram { .. } => None,
    }
}

fn target_prompt<'a>(agent: &'a AgentProfile, target: &PromptTarget) -> &'a str {
    match (&agent.runtime, target) {
        (
            AgentRuntimeConfig::CliHarness { system_prompt, .. },
            PromptTarget::AgentSystemPrompt { .. },
        ) => system_prompt,
        (
            AgentRuntimeConfig::CliHarness { main_prompt, .. },
            PromptTarget::AgentMainPrompt { .. } | PromptTarget::FlowNodeTask { .. },
        ) => main_prompt,
        (AgentRuntimeConfig::CustomProgram { .. }, _) => "",
    }
}

fn is_unsafe_id(id: &str) -> bool {
    id.trim_start().starts_with('-') || id.chars().any(char::is_whitespace)
}

/// The candidate agent a variant runs: a copy of `saved` with the variant's prompt, model,
/// effort and plugin changes. The saved agent is never changed. A variant holding a secret
/// pattern, or an unsafe model or effort id, is refused.
///
/// # Errors
/// [`LabRefusal::Secret`], [`LabRefusal::UnsafeModel`] or [`LabRefusal::NotPromptAgent`].
pub fn resolve_variant_agent(
    saved: &AgentProfile,
    target: &PromptTarget,
    variant: &PromptVariant,
) -> Result<AgentProfile, LabRefusal> {
    let plugins = variant
        .plugins
        .as_ref()
        .map(|p| serde_json::to_string(p).unwrap_or_default());
    let fields = [
        ("label", Some(variant.label.as_str())),
        ("text", Some(variant.text.as_str())),
        ("model", variant.model.as_deref()),
        ("effort", variant.effort.as_ref().map(|e| e.as_str())),
        ("plugins", plugins.as_deref()),
    ];
    for (field, value) in fields {
        if let Some(pattern) = value.and_then(|v| collect_secret_pattern_hits(v).into_iter().next())
        {
            return Err(LabRefusal::Secret {
                field: field.to_owned(),
                pattern,
            });
        }
    }
    if fields[2..4]
        .iter()
        .any(|(_, v)| v.is_some_and(is_unsafe_id))
    {
        return Err(LabRefusal::UnsafeModel);
    }
    let mut candidate = saved.clone();
    let AgentRuntimeConfig::CliHarness {
        model,
        effort,
        system_prompt,
        main_prompt,
        ..
    } = &mut candidate.runtime
    else {
        return Err(LabRefusal::NotPromptAgent);
    };
    match target {
        PromptTarget::AgentSystemPrompt { .. } => variant.text.clone_into(system_prompt),
        PromptTarget::AgentMainPrompt { .. } | PromptTarget::FlowNodeTask { .. } => {
            variant.text.clone_into(main_prompt);
        }
    }
    if let Some(m) = &variant.model {
        m.clone_into(model);
    }
    if variant.effort.is_some() {
        effort.clone_from(&variant.effort);
    }
    if let Some(overrides) = &variant.plugins {
        let meta = candidate
            .ui_meta
            .get_or_insert_with(AgentUiMetadata::default);
        let merged = meta.plugins.get_or_insert_with(BTreeMap::new);
        merged.extend(overrides.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    Ok(candidate)
}

fn price_usd(
    catalogs: &BTreeMap<HarnessId, HarnessCatalogView>,
    harness: &HarnessId,
    model: Option<&str>,
    usage: TokenUsage,
) -> Option<f64> {
    let catalog = catalogs.get(harness)?;
    let model = model.or(catalog.default_model.as_deref())?;
    let price = catalog
        .entries
        .iter()
        .find(|e| e.model.id == model)?
        .model
        .price_per_mtok?;
    #[allow(clippy::cast_precision_loss)]
    let cost = (usage.input_tokens as f64)
        .mul_add(price.input, usage.output_tokens as f64 * price.output)
        / 1_000_000.0;
    Some(cost)
}

fn average(past: &[TokenUsage]) -> Option<TokenUsage> {
    let n = u64::try_from(past.len()).ok().filter(|n| *n > 0)?;
    let sum = past
        .iter()
        .fold(TokenUsage::default(), |a, u| a.saturating_add(u));
    Some(TokenUsage {
        input_tokens: sum.input_tokens / n,
        output_tokens: sum.output_tokens / n,
    })
}

fn case_text(input: &LabCaseInput) -> &str {
    match input {
        LabCaseInput::Written { text } => text,
        LabCaseInput::RecordedInvocation { .. } => "",
    }
}

/// What the experiment would run and cost. Cell runs are cases × (1 + variants), the baseline
/// (the target's current saved version) first in every case; a blind judge adds one run per
/// case and variant. A run's tokens are the target's average past run, its input adjusted by the
/// size of the arm's prompt; without past runs the input is estimated from the texts and the
/// output counts as 0. A run whose model has no catalog price makes the cost unknown, and an
/// unknown cost counts as over a cost limit.
///
/// # Errors
/// A variant [`resolve_variant_agent`] refuses, or a missing or non-CLI target or judge agent.
pub fn compute_lab_preflight(input: &LabPreflightInput<'_>) -> Result<LabPreflight, LabRefusal> {
    let exp = input.experiment;
    let (harness, saved_model) =
        cli_runtime(input.target_agent).ok_or(LabRefusal::NotPromptAgent)?;
    let judge = match &exp.scoring {
        LabScoring::ChecksOnly => None,
        LabScoring::BlindJudge { judge_agent_id } => Some(
            input
                .judge_agent
                .filter(|a| &a.id == judge_agent_id)
                .and_then(cli_runtime)
                .ok_or(LabRefusal::NotPromptAgent)?,
        ),
    };
    let baseline_tokens = estimate_token_count(target_prompt(input.target_agent, &exp.target));
    let mut arms = vec![(LabArm::Baseline, saved_model.to_owned(), baseline_tokens)];
    for variant in &exp.variants {
        let candidate = resolve_variant_agent(input.target_agent, &exp.target, variant)?;
        let model = cli_runtime(&candidate).map_or("", |(_, m)| m).to_owned();
        let arm = LabArm::Variant {
            variant_id: variant.variant_id.clone(),
        };
        arms.push((arm, model, estimate_token_count(&variant.text)));
    }
    let past = average(input.past_runs);
    let mut runs = Vec::new();
    let mut per_harness: BTreeMap<&HarnessId, u32> = BTreeMap::new();
    let mut tokens = TokenUsage::default();
    let mut cost = Some(0.0);
    let mut add = |h: &HarnessId, model: Option<&str>, usage: TokenUsage| {
        tokens = tokens.saturating_add(&usage);
        cost = cost
            .zip(price_usd(input.catalogs, h, model, usage))
            .map(|(a, b)| a + b);
    };
    for case in &exp.cases {
        let case_tokens = estimate_token_count(case_text(&case.input));
        let base_in = past.map_or(baseline_tokens + case_tokens, |p| p.input_tokens as usize);
        let output = past.map_or(0, |p| p.output_tokens);
        for (arm, model, prompt_tokens) in &arms {
            let model = (!model.trim().is_empty()).then(|| model.clone());
            let input_tokens = (base_in + prompt_tokens).saturating_sub(baseline_tokens) as u64;
            add(
                harness,
                model.as_deref(),
                TokenUsage {
                    input_tokens,
                    output_tokens: output,
                },
            );
            *per_harness.entry(harness).or_default() += 1;
            runs.push(LabPlannedRun {
                cell: LabRunRef {
                    experiment_id: exp.experiment_id.clone(),
                    case_id: case.case_id.clone(),
                    arm: arm.clone(),
                },
                harness_id: harness.clone(),
                model,
            });
        }
        if let Some((judge_harness, judge_model)) = judge {
            let judge_model = (!judge_model.trim().is_empty()).then_some(judge_model);
            for _ in &exp.variants {
                let input_tokens = (case_tokens as u64).saturating_add(output.saturating_mul(2));
                add(
                    judge_harness,
                    judge_model,
                    TokenUsage {
                        input_tokens,
                        output_tokens: 0,
                    },
                );
                *per_harness.entry(judge_harness).or_default() += 1;
            }
        }
    }
    let pairs = u32::try_from(exp.cases.len().saturating_mul(exp.variants.len()));
    let judge_runs = if judge.is_some() {
        pairs.unwrap_or(u32::MAX)
    } else {
        0
    };
    let total_runs = u32::try_from(runs.len())
        .unwrap_or(u32::MAX)
        .saturating_add(judge_runs);
    let limits = &exp.limits;
    let exceeded_limits = [
        (LabLimitKind::Runs, total_runs > limits.max_runs.get()),
        (
            LabLimitKind::EstimatedTokens,
            limits
                .max_estimated_tokens
                .is_some_and(|max| tokens.total() > max),
        ),
        (
            LabLimitKind::EstimatedCost,
            limits
                .max_estimated_cost_usd
                .is_some_and(|max| cost.is_none_or(|c| c > max)),
        ),
    ]
    .into_iter()
    .filter_map(|(kind, over)| over.then_some(kind))
    .collect();
    let runs_per_plan: Vec<LabRunsPerPlan> = per_harness
        .into_iter()
        .map(|(h, runs)| LabRunsPerPlan {
            harness_id: h.clone(),
            plan_label: input.plan_labels.get(h).cloned(),
            runs,
        })
        .collect();
    let canonical = serde_json::json!([
        exp.experiment_id,
        exp.target,
        exp.variants,
        exp.cases,
        exp.scoring,
        exp.limits,
        input.baseline_revision,
        runs,
        judge_runs,
        runs_per_plan,
        tokens,
        cost,
    ]);
    let hash = blake3::hash(canonical.to_string().as_bytes())
        .to_hex()
        .to_string();
    Ok(LabPreflight {
        experiment_id: exp.experiment_id.clone(),
        baseline_revision: input.baseline_revision,
        runs,
        judge_runs,
        runs_per_plan,
        estimated_tokens: tokens,
        estimated_cost_usd: cost,
        exceeded_limits,
        preflight_hash: Blake3Hash::new(hash),
    })
}

/// The steps to run, one after the other: for every case the baseline, then each variant, then
/// the judge runs of that case. Refused when the experiment changed since the user confirmed
/// `confirmed_hash` or would pass a limit.
///
/// # Errors
/// [`LabRefusal::StalePreflight`], [`LabRefusal::OverLimits`] or a preflight refusal.
pub fn build_lab_execution_plan(
    input: &LabPreflightInput<'_>,
    confirmed_hash: &Blake3Hash,
) -> Result<Vec<LabPlanStep>, LabRefusal> {
    let preflight = compute_lab_preflight(input)?;
    if &preflight.preflight_hash != confirmed_hash {
        return Err(LabRefusal::StalePreflight);
    }
    if !preflight.exceeded_limits.is_empty() {
        return Err(LabRefusal::OverLimits {
            limits: preflight.exceeded_limits,
        });
    }
    let judged = preflight.judge_runs > 0;
    let mut steps = Vec::new();
    for case in &input.experiment.cases {
        let in_case = |r: &&LabPlannedRun| r.cell.case_id == case.case_id;
        let cells: Vec<&LabPlannedRun> = preflight.runs.iter().filter(in_case).collect();
        steps.extend(cells.iter().map(|r| LabPlanStep::Cell((*r).clone())));
        let variants = cells.iter().filter(|r| r.cell.arm != LabArm::Baseline);
        steps.extend(variants.filter(|_| judged).map(|r| LabPlanStep::Judge {
            case_id: case.case_id.clone(),
            compared: [LabArm::Baseline, r.cell.arm.clone()],
        }));
    }
    Ok(steps)
}

fn arm_key(arm: &LabArm) -> String {
    match arm {
        LabArm::Baseline => "baseline".to_owned(),
        LabArm::Variant { variant_id } => format!("variant:{variant_id}"),
    }
}

/// A judge prompt showing two outputs of one case as `A` and `B`, with nothing about the arm,
/// model, harness, agent or author behind either. The order comes from a hash of the two cells,
/// so it is the same whichever order the outputs are passed in.
#[must_use]
pub fn prepare_blind_judge_prompt(
    experiment_id: &LabExperimentId,
    case_id: &LabCaseId,
    task: &str,
    first: (&LabArm, &str),
    second: (&LabArm, &str),
) -> BlindJudgePrompt {
    let (mut a, mut b) = if arm_key(first.0) <= arm_key(second.0) {
        (first, second)
    } else {
        (second, first)
    };
    let seed = format!(
        "{experiment_id}\0{case_id}\0{}\0{}",
        arm_key(a.0),
        arm_key(b.0)
    );
    if blake3::hash(seed.as_bytes()).as_bytes()[0] & 1 == 1 {
        std::mem::swap(&mut a, &mut b);
    }
    let prompt = format!(
        "You compare two answers to the same task. Who or what wrote either one is not told; \
         judge only what is written.\n\n## Task\n\n{}\n\n## Output A\n\n{}\n\n## Output B\n\n{}\n\n\
         Compare them on correctness, completeness and clarity. End your reply with exactly one \
         line: `VERDICT: A`, `VERDICT: B` or `VERDICT: TIE`.\n",
        task.trim(),
        a.1.trim(),
        b.1.trim(),
    );
    BlindJudgePrompt {
        prompt,
        order: [a.0.clone(), b.0.clone()],
    }
}

/// Maps the judge's last `VERDICT:` line back to the arm behind `A` or `B`, or to a tie.
#[must_use]
pub fn unblind_judge_verdict(order: &[LabArm; 2], reply: &str) -> JudgeOutcome {
    let mark = |c: char| matches!(c, '`' | '*' | '.') || c.is_whitespace();
    let verdict = reply.lines().rev().find_map(|line| {
        let (head, rest) = line.trim_matches(mark).split_once(':')?;
        head.trim_matches(mark)
            .eq_ignore_ascii_case("verdict")
            .then(|| rest.trim_matches(mark).to_ascii_uppercase())
    });
    match verdict.as_deref() {
        Some("A") => JudgeOutcome::Winner {
            arm: order[0].clone(),
        },
        Some("B") => JudgeOutcome::Winner {
            arm: order[1].clone(),
        },
        Some("TIE") => JudgeOutcome::Tie,
        Some(_) | None => JudgeOutcome::NoVerdict {
            reason: "the judge gave no VERDICT line of A, B or TIE".to_owned(),
        },
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use flow_contracts::HarnessModelDef;
    use serde_json::{Value, json};

    fn agent(id: &str, harness: &str, model: &str) -> AgentProfile {
        let tools = json!({"read": true, "edit": false, "shell": false, "web": false, "library_item_ids": []});
        serde_json::from_value(json!({"id": id, "project_id": null, "name": format!("Name {id}"),
            "role": "r", "avatar_cas_hash": null, "output_contract": {"kind": "any"},
            "runtime": {"runtime_kind": "cli_harness", "provider": harness, "model": model,
                "effort": null, "system_prompt": "Be careful.", "main_prompt": "Do it.", "tools": tools},
            "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": null},
            "ui_meta": null, "created_at_utc_ms": 1, "updated_at_utc_ms": 1}))
        .unwrap()
    }

    fn experiment(cases: usize, variants: Value, scoring: Value, limits: Value) -> LabExperiment {
        let cases: Vec<Value> = (0..cases)
            .map(|i| json!({"case_id": format!("c{i}"), "label": "L", "input": {"kind": "written", "text": "Fix it"}}))
            .collect();
        serde_json::from_value(json!({"experiment_id": "lab_1", "name": "N",
            "target": {"kind": "agent_main_prompt", "agent_id": "agt_t"}, "variants": variants,
            "cases": cases, "scoring": scoring, "limits": limits, "created_at_utc_ms": 1}))
        .unwrap()
    }

    fn catalogs(input_price: f64) -> BTreeMap<HarnessId, HarnessCatalogView> {
        let model = |id: &str| -> HarnessModelDef {
            serde_json::from_value(json!({"id": id, "label": id, "efforts": [],
                "price_per_mtok": {"input": input_price, "output": 2.0}}))
            .unwrap()
        };
        BTreeMap::from([
            (
                HarnessId::new("h1"),
                HarnessCatalogView::from_shipped_models(&[model("m1")], None),
            ),
            (
                HarnessId::new("h2"),
                HarnessCatalogView::from_shipped_models(&[model("jm")], Some("jm".to_owned())),
            ),
        ])
    }

    const PAST: [TokenUsage; 2] = [
        TokenUsage {
            input_tokens: 1000,
            output_tokens: 500,
        },
        TokenUsage {
            input_tokens: 3000,
            output_tokens: 1500,
        },
    ];
    const JUDGE: &str = r#"{"kind": "blind_judge", "judge_agent_id": "agt_j"}"#;

    fn with_input<R>(
        exp: &LabExperiment,
        revision: u32,
        price: f64,
        past: &[TokenUsage],
        f: impl FnOnce(&LabPreflightInput<'_>) -> R,
    ) -> R {
        let (target, judge, cats) = (
            agent("agt_t", "h1", "m1"),
            agent("agt_j", "h2", ""),
            catalogs(price),
        );
        let labels = BTreeMap::from([(HarnessId::new("h1"), "Max".to_owned())]);
        f(&LabPreflightInput {
            experiment: exp,
            baseline_revision: revision,
            target_agent: &target,
            judge_agent: Some(&judge),
            catalogs: &cats,
            plan_labels: &labels,
            past_runs: past,
        })
    }

    fn preflight(
        exp: &LabExperiment,
        revision: u32,
        price: f64,
        past: &[TokenUsage],
    ) -> Result<LabPreflight, LabRefusal> {
        with_input(exp, revision, price, past, compute_lab_preflight)
    }

    fn vars(n: usize) -> Value {
        (0..n)
            .map(|i| json!({"variant_id": format!("v{i}"), "label": "L", "text": "Do it well."}))
            .collect()
    }

    #[test]
    fn preflight_counts_groups_and_estimates() {
        let checks = json!({"kind": "checks_only"});
        let judge: Value = serde_json::from_str(JUDGE).unwrap();
        // (cases, variants, scoring) -> (cell runs, judge runs, runs per harness)
        let rows = [
            (2, 2, &checks, 6, 0, vec![6]),
            (3, 1, &judge, 6, 3, vec![6, 3]),
            (1, 0, &judge, 1, 0, vec![1]),
        ];
        for (cases, variants, scoring, cells, judges, per_plan) in rows {
            let exp = experiment(
                cases,
                vars(variants),
                scoring.clone(),
                json!({"max_runs": 99}),
            );
            let p = preflight(&exp, 1, 1.0, &PAST).unwrap();
            assert_eq!((p.runs.len(), p.judge_runs), (cells, judges));
            assert_eq!(
                p.runs_per_plan
                    .iter()
                    .map(|r| r.runs as usize)
                    .collect::<Vec<_>>(),
                per_plan
            );
            assert_eq!(p.runs_per_plan[0].plan_label.as_deref(), Some("Max"));
            assert!(
                p.runs
                    .chunks(variants + 1)
                    .all(|c| c[0].cell.arm == LabArm::Baseline)
            );
        }
        let exp = experiment(1, json!([]), checks.clone(), json!({"max_runs": 9}));
        let p = preflight(&exp, 1, 1.0, &PAST).unwrap();
        assert_eq!(
            p.estimated_tokens,
            TokenUsage {
                input_tokens: 2000,
                output_tokens: 1000
            }
        );
        assert_eq!(p.estimated_cost_usd, Some(0.004));
        let unpriced = json!([{"variant_id": "v", "label": "L", "text": "x", "model": "m9"}]);
        let p = preflight(
            &experiment(
                1,
                unpriced,
                checks,
                json!({"max_runs": 9, "max_estimated_cost_usd": 9.0}),
            ),
            1,
            1.0,
            &PAST,
        )
        .unwrap();
        assert_eq!(p.estimated_cost_usd, None);
        assert_eq!(p.exceeded_limits, [LabLimitKind::EstimatedCost]);
    }

    #[test]
    fn limits_refuse_a_plan_and_a_valid_plan_is_sequential_baseline_first() {
        use LabLimitKind::{EstimatedCost, EstimatedTokens, Runs};
        let rows = [
            (json!({"max_runs": 10}), vec![]),
            (json!({"max_runs": 9}), vec![Runs]),
            (
                json!({"max_runs": 10, "max_estimated_tokens": 10_000}),
                vec![EstimatedTokens],
            ),
            (
                json!({"max_runs": 10, "max_estimated_cost_usd": 0.001}),
                vec![EstimatedCost],
            ),
            (
                json!({"max_runs": 1, "max_estimated_tokens": 1, "max_estimated_cost_usd": 0.0}),
                vec![Runs, EstimatedTokens, EstimatedCost],
            ),
        ];
        for (limits, exceeded) in rows {
            let exp = experiment(2, vars(2), serde_json::from_str(JUDGE).unwrap(), limits);
            let p = preflight(&exp, 1, 1.0, &PAST).unwrap();
            assert_eq!(p.exceeded_limits, exceeded);
            let (stale, plan) = with_input(&exp, 1, 1.0, &PAST, |input| {
                let stale = build_lab_execution_plan(input, &Blake3Hash::new("old"));
                (stale, build_lab_execution_plan(input, &p.preflight_hash))
            });
            assert_eq!(stale, Err(LabRefusal::StalePreflight));
            if !exceeded.is_empty() {
                assert_eq!(plan, Err(LabRefusal::OverLimits { limits: exceeded }));
                continue;
            }
            let kinds: Vec<String> = plan
                .unwrap()
                .iter()
                .map(|s| match s {
                    LabPlanStep::Cell(r) => format!("{}:{}", r.cell.case_id, arm_key(&r.cell.arm)),
                    LabPlanStep::Judge { case_id, compared } => {
                        format!("{case_id}:judge:{}", arm_key(&compared[1]))
                    }
                })
                .collect();
            assert_eq!(
                kinds,
                [
                    "c0:baseline",
                    "c0:variant:v0",
                    "c0:variant:v1",
                    "c0:judge:variant:v0",
                    "c0:judge:variant:v1",
                    "c1:baseline",
                    "c1:variant:v0",
                    "c1:variant:v1",
                    "c1:judge:variant:v0",
                    "c1:judge:variant:v1"
                ]
            );
        }
    }

    #[test]
    fn variant_agent_is_a_candidate_copy_and_secrets_are_refused() {
        let saved = agent("agt_t", "h1", "m1");
        let system = PromptTarget::AgentSystemPrompt {
            agent_id: saved.id.clone(),
        };
        let main = PromptTarget::AgentMainPrompt {
            agent_id: saved.id.clone(),
        };
        let secret = |f: &str| {
            Err(LabRefusal::Secret {
                field: f.to_owned(),
                pattern: String::new(),
            })
        };
        let rows = [
            (
                &system,
                json!({"text": "New sys", "model": "m2"}),
                Ok(("New sys", "Do it.", "m2")),
            ),
            (
                &main,
                json!({"text": "New main"}),
                Ok(("Be careful.", "New main", "m1")),
            ),
            (
                &main,
                json!({"text": "Use sk-ant-a1a1a1a1a1a1a1a1a1a1"}),
                secret("text"),
            ),
            (
                &main,
                json!({"text": "x", "plugins": {"p": {"settings": {"k": "ghp_a1a1a1a1a1a1a1a1a1a1"}}}}),
                secret("plugins"),
            ),
            (
                &main,
                json!({"text": "x", "model": "--yolo"}),
                Err(LabRefusal::UnsafeModel),
            ),
        ];
        for (target, extra, expected) in rows {
            let mut v = json!({"variant_id": "v", "label": "L"});
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let got = resolve_variant_agent(&saved, target, &serde_json::from_value(v).unwrap())
                .map(|a| match a.runtime {
                    AgentRuntimeConfig::CliHarness {
                        system_prompt,
                        main_prompt,
                        model,
                        ..
                    } => (system_prompt, main_prompt, model),
                    AgentRuntimeConfig::CustomProgram { .. } => unreachable!(),
                });
            match (got, expected) {
                (Ok(g), Ok((s, m, md))) => {
                    assert_eq!((g.0.as_str(), g.1.as_str(), g.2.as_str()), (s, m, md))
                }
                (
                    Err(LabRefusal::Secret { field, .. }),
                    Err(LabRefusal::Secret { field: want, .. }),
                ) => assert_eq!(field, want),
                (g, e) => assert_eq!(g.map(|_| ()), e.map(|_| ())),
            }
        }
        assert_eq!(saved, agent("agt_t", "h1", "m1"));
    }

    #[test]
    fn blind_prompt_hides_arms_reproduces_and_unblinds() {
        let (exp, base) = (LabExperimentId::new("lab_1"), LabArm::Baseline);
        let draft = LabArm::Variant {
            variant_id: "var_hidden".into(),
        };
        let mut baseline_first = Vec::new();
        for i in 0..8 {
            let case = LabCaseId::new(format!("c{i}"));
            let p = prepare_blind_judge_prompt(
                &exp,
                &case,
                "Task",
                (&base, "old answer\n"),
                (&draft, "  new answer"),
            );
            let swapped = prepare_blind_judge_prompt(
                &exp,
                &case,
                "Task",
                (&draft, "  new answer"),
                (&base, "old answer\n"),
            );
            assert_eq!(p, swapped);
            for hidden in ["var_hidden", "baseline", "variant", "lab_1", "c0"] {
                assert!(!p.prompt.to_lowercase().contains(hidden), "{hidden}");
            }
            assert!(p.prompt.contains("answer\n\n## Output B") && !p.prompt.contains("\n\n  new"));
            baseline_first.push(p.order[0] == base);
            let rows = [
                (
                    "ok\nVERDICT: A",
                    JudgeOutcome::Winner {
                        arm: p.order[0].clone(),
                    },
                ),
                (
                    "**Verdict:** B.",
                    JudgeOutcome::Winner {
                        arm: p.order[1].clone(),
                    },
                ),
                ("`verdict: tie`", JudgeOutcome::Tie),
            ];
            for (reply, outcome) in rows {
                assert_eq!(unblind_judge_verdict(&p.order, reply), outcome);
            }
            assert!(matches!(
                unblind_judge_verdict(&p.order, "A is better"),
                JudgeOutcome::NoVerdict { .. }
            ));
        }
        assert!(baseline_first.contains(&true) && baseline_first.contains(&false));
    }

    #[test]
    fn preflight_hash_is_stable_and_follows_runs_and_cost() {
        let exp = experiment(
            1,
            vars(1),
            json!({"kind": "checks_only"}),
            json!({"max_runs": 9}),
        );
        let hash = |e: &LabExperiment, rev: u32, price: f64, past: &[TokenUsage]| {
            preflight(e, rev, price, past).unwrap().preflight_hash
        };
        let base = hash(&exp, 1, 1.0, &PAST);
        assert_eq!(base, hash(&exp, 1, 1.0, &PAST));
        assert_eq!(
            base,
            hash(
                &LabExperiment {
                    name: "Other".into(),
                    created_at_utc_ms: 5,
                    ..exp.clone()
                },
                1,
                1.0,
                &PAST
            )
        );
        let mut text = exp.clone();
        text.variants[0].text = "Changed".into();
        let rows = [
            hash(&exp, 2, 1.0, &PAST),
            hash(&exp, 1, 3.0, &PAST),
            hash(&exp, 1, 1.0, &PAST[..1]),
            hash(&text, 1, 1.0, &PAST),
            hash(
                &experiment(
                    2,
                    vars(1),
                    json!({"kind": "checks_only"}),
                    json!({"max_runs": 9}),
                ),
                1,
                1.0,
                &PAST,
            ),
            hash(
                &experiment(
                    1,
                    vars(1),
                    json!({"kind": "checks_only"}),
                    json!({"max_runs": 8}),
                ),
                1,
                1.0,
                &PAST,
            ),
        ];
        for (i, changed) in rows.iter().enumerate() {
            assert_ne!(changed, &base, "row {i}");
        }
    }
}
