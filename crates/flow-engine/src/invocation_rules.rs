//! Pure rules of one agent invocation: which tools it really gets, how much of its time budget
//! is left, whether it may consult again, how it ended and what each model spent across the
//! first attempt and the repair retry. The invocation runner in the daemon does the I/O.

use std::{collections::BTreeMap, time::Duration};

use flow_contracts::{
    HarnessId, InvocationBudgets, OutputKind, OutputValidationRecord, ToolPermissions,
    harness::AdapterErrorClass,
    session_runtime::{InvocationKind, InvocationModelUsage},
    tools::{AgentToolName, ToolGrantSet},
};

/// The tools an invocation runs with. A consult only answers a question, so it keeps at most
/// reading and the web whatever the agent itself is granted; a work invocation keeps them all.
#[must_use]
pub fn effective_tool_permissions(
    kind: InvocationKind,
    granted: &ToolPermissions,
) -> ToolPermissions {
    match kind {
        InvocationKind::Work => granted.clone(),
        InvocationKind::Consult => ToolPermissions {
            read: granted.read,
            edit: false,
            shell: false,
            web: granted.web,
            library_item_ids: Vec::new(),
        },
    }
}

const fn is_grantable_run_tool(tool: AgentToolName) -> bool {
    match tool {
        AgentToolName::AskAgent
        | AgentToolName::AskUser
        | AgentToolName::SubmitOutput
        | AgentToolName::SaveArtifact
        | AgentToolName::GetArtifact
        | AgentToolName::StateGet
        | AgentToolName::StateSet
        | AgentToolName::OpenContext
        | AgentToolName::ReportKpi
        | AgentToolName::ListTemplates
        | AgentToolName::FillTemplate
        | AgentToolName::MakePicture
        | AgentToolName::AskForPicture
        | AgentToolName::SaveAsset => true,
        AgentToolName::HostModuleTool
        | AgentToolName::PluginTool
        | AgentToolName::CoordinatorCommand => false,
    }
}

/// Run tools an invocation keeps: work keeps every grantable run tool (never log-only variants),
/// while a consult keeps only those that read and clears `writable_paths` and `ask_agents`.
#[must_use]
pub fn effective_tool_grants(kind: InvocationKind, granted: &ToolGrantSet) -> ToolGrantSet {
    match kind {
        InvocationKind::Work => ToolGrantSet {
            tools: granted
                .tools
                .iter()
                .copied()
                .filter(|tool| is_grantable_run_tool(*tool))
                .collect(),
            ask_agents: granted.ask_agents.clone(),
            writable_paths: granted.writable_paths.clone(),
        },
        InvocationKind::Consult => ToolGrantSet {
            tools: granted
                .tools
                .iter()
                .copied()
                .filter(|tool| match tool {
                    AgentToolName::GetArtifact
                    | AgentToolName::StateGet
                    | AgentToolName::OpenContext
                    | AgentToolName::ListTemplates => true,
                    AgentToolName::AskAgent
                    | AgentToolName::AskUser
                    | AgentToolName::SubmitOutput
                    | AgentToolName::SaveArtifact
                    | AgentToolName::StateSet
                    | AgentToolName::ReportKpi
                    | AgentToolName::HostModuleTool
                    | AgentToolName::PluginTool
                    | AgentToolName::CoordinatorCommand
                    | AgentToolName::FillTemplate
                    | AgentToolName::MakePicture
                    | AgentToolName::AskForPicture
                    | AgentToolName::SaveAsset => false,
                })
                .collect(),
            ask_agents: Vec::new(),
            writable_paths: Vec::new(),
        },
    }
}

/// Time left of the invocation's budget after `elapsed`, shared by the first attempt and the
/// repair retry. `None` once the budget is spent: the invocation ends as `Timeout`.
#[must_use]
pub fn remaining_timeout(budgets: &InvocationBudgets, elapsed: Duration) -> Option<Duration> {
    Duration::from_secs(u64::from(budgets.timeout_secs.get()))
        .checked_sub(elapsed)
        .filter(|left| !left.is_zero())
}

/// Whether an invocation that already made `consults_used` consults may ask another agent.
/// No cap means no limit.
#[must_use]
pub fn may_consult(budgets: &InvocationBudgets, consults_used: u32) -> bool {
    budgets.max_consults.is_none_or(|cap| consults_used < cap)
}

/// How an invocation ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvocationOutcome {
    Completed,
    Failed(AdapterErrorClass),
}

impl InvocationOutcome {
    /// The value of `InvocationResult::error_class`: `None` exactly when it completed.
    #[must_use]
    pub const fn error_class(self) -> Option<AdapterErrorClass> {
        match self {
            Self::Completed => None,
            Self::Failed(class) => Some(class),
        }
    }
}

/// Completed only when the process succeeded and, if the step asks for an output, the last
/// output attempt passed its contract. A missing or still refused output fails as
/// `InvalidOutput`; a failed process keeps its own class.
#[must_use]
pub fn classify_invocation_outcome(
    execution: Result<(), AdapterErrorClass>,
    expected_output: Option<OutputKind>,
    validation: &[OutputValidationRecord],
) -> InvocationOutcome {
    if let Err(class) = execution {
        return InvocationOutcome::Failed(class);
    }
    if expected_output.is_none() {
        return InvocationOutcome::Completed;
    }
    let last_passed = validation
        .iter()
        .max_by_key(|record| record.attempt)
        .is_some_and(|record| record.passed);
    if last_passed {
        InvocationOutcome::Completed
    } else {
        InvocationOutcome::Failed(AdapterErrorClass::InvalidOutput)
    }
}

/// Sums every usage report of an invocation (first attempt and repair retries) per
/// `(harness_id, model)`. Cost stays `None` only when no report of that model had one.
#[must_use]
pub fn aggregate_usage_by_model<'a>(
    reports: impl IntoIterator<Item = (&'a HarnessId, &'a InvocationModelUsage)>,
) -> Vec<(HarnessId, InvocationModelUsage)> {
    let mut sums: BTreeMap<(HarnessId, String), InvocationModelUsage> = BTreeMap::new();
    for (harness_id, report) in reports {
        let key = (harness_id.clone(), report.model.clone());
        match sums.get_mut(&key) {
            None => {
                sums.insert(key, report.clone());
            }
            Some(sum) => {
                sum.usage = sum.usage.saturating_add(&report.usage);
                sum.cached_input_tokens = sum
                    .cached_input_tokens
                    .saturating_add(report.cached_input_tokens);
                sum.cache_write_tokens = sum
                    .cache_write_tokens
                    .saturating_add(report.cache_write_tokens);
                sum.reasoning_tokens = sum.reasoning_tokens.saturating_add(report.reasoning_tokens);
                sum.cost_usd = match (sum.cost_usd, report.cost_usd) {
                    (Some(a), Some(b)) => Some(a + b),
                    (a, b) => a.or(b),
                };
            }
        }
    }
    sums.into_iter()
        .map(|((harness_id, _), usage)| (harness_id, usage))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::TokenUsage;

    use super::*;

    fn budgets(timeout_secs: u32, max_consults: Option<u32>) -> InvocationBudgets {
        InvocationBudgets {
            timeout_secs: NonZeroU32::new(timeout_secs).unwrap_or(NonZeroU32::MIN),
            max_turns: None,
            max_consults,
        }
    }

    fn record(attempt: u32, passed: bool) -> OutputValidationRecord {
        OutputValidationRecord {
            expected_kind: OutputKind::Text,
            delivered_kind: Some(OutputKind::Text),
            passed,
            errors: Vec::new(),
            attempt: NonZeroU32::new(attempt).unwrap_or(NonZeroU32::MIN),
        }
    }

    #[test]
    fn consult_keeps_only_reading_run_tools() {
        let grantable = vec![
            AgentToolName::AskAgent,
            AgentToolName::AskUser,
            AgentToolName::SubmitOutput,
            AgentToolName::SaveArtifact,
            AgentToolName::GetArtifact,
            AgentToolName::StateGet,
            AgentToolName::StateSet,
            AgentToolName::OpenContext,
            AgentToolName::ReportKpi,
            AgentToolName::ListTemplates,
            AgentToolName::FillTemplate,
            AgentToolName::MakePicture,
            AgentToolName::AskForPicture,
            AgentToolName::SaveAsset,
        ];
        let mut tools = grantable.clone();
        tools.extend([
            AgentToolName::HostModuleTool,
            AgentToolName::PluginTool,
            AgentToolName::CoordinatorCommand,
        ]);
        let all = ToolGrantSet {
            tools,
            ask_agents: vec!["reviewer".into()],
            writable_paths: vec!["docs".into()],
        };
        let work = effective_tool_grants(InvocationKind::Work, &all);
        assert_eq!(work.tools, grantable);
        assert_eq!(work.ask_agents, all.ask_agents);
        assert_eq!(work.writable_paths, all.writable_paths);
        let consult = effective_tool_grants(InvocationKind::Consult, &all);
        assert_eq!(
            consult.tools,
            vec![
                AgentToolName::GetArtifact,
                AgentToolName::StateGet,
                AgentToolName::OpenContext,
                AgentToolName::ListTemplates
            ]
        );
        assert!(consult.ask_agents.is_empty() && consult.writable_paths.is_empty());
    }

    #[test]
    fn consult_is_capped_to_read_and_web() {
        let all = ToolPermissions {
            read: true,
            edit: true,
            shell: true,
            web: true,
            library_item_ids: vec!["mcp_x".into()],
        };
        let none = ToolPermissions {
            read: false,
            edit: false,
            shell: false,
            web: false,
            library_item_ids: Vec::new(),
        };
        assert_eq!(effective_tool_permissions(InvocationKind::Work, &all), all);
        let consult = effective_tool_permissions(InvocationKind::Consult, &all);
        assert!(consult.read && consult.web && !consult.edit && !consult.shell);
        assert!(consult.library_item_ids.is_empty());
        assert_eq!(
            effective_tool_permissions(InvocationKind::Consult, &none),
            none
        );
    }

    #[test]
    fn timeout_budget_and_consult_cap() {
        let b = budgets(300, Some(2));
        let cases = [
            (0, Some(300)),
            (120, Some(180)),
            (299, Some(1)),
            (300, None),
            (900, None),
        ];
        for (elapsed, left) in cases {
            assert_eq!(
                remaining_timeout(&b, Duration::from_secs(elapsed)),
                left.map(Duration::from_secs),
                "elapsed {elapsed}s"
            );
        }
        assert!(may_consult(&b, 0) && may_consult(&b, 1) && !may_consult(&b, 2));
        assert!(!may_consult(&budgets(300, Some(0)), 0));
        assert!(may_consult(&budgets(300, None), 1000));
    }

    #[test]
    fn outcome_classification_covers_every_error_class() {
        use AdapterErrorClass as E;
        let ok = InvocationOutcome::Completed;
        for class in [
            E::Timeout,
            E::RateLimit,
            E::ModelNotFound,
            E::LocalServerUnreachable,
            E::ToolServerUnreachable,
            E::InvalidOutput,
            E::Cancelled,
            E::ProviderNotSupported,
            E::Stuck,
            E::InternalError,
        ] {
            let out = classify_invocation_outcome(Err(class), None, &[record(1, true)]);
            assert_eq!(out.error_class(), Some(class));
        }
        let text = Some(OutputKind::Text);
        let cases = [
            (None, vec![], ok),
            (text, vec![record(1, true)], ok),
            (text, vec![record(1, false), record(2, true)], ok),
            (text, vec![], InvocationOutcome::Failed(E::InvalidOutput)),
            (
                text,
                vec![record(1, false), record(2, false)],
                InvocationOutcome::Failed(E::InvalidOutput),
            ),
        ];
        for (expected, records, want) in cases {
            assert_eq!(
                classify_invocation_outcome(Ok(()), expected, &records),
                want
            );
        }
        assert_eq!(ok.error_class(), None);
    }

    #[test]
    fn usage_sums_across_attempts_per_harness_and_model() {
        let usage = |model: &str, input, output, cached, cost| InvocationModelUsage {
            model: model.into(),
            usage: TokenUsage {
                input_tokens: input,
                output_tokens: output,
            },
            cached_input_tokens: cached,
            cache_write_tokens: 1,
            reasoning_tokens: 2,
            cost_usd: cost,
        };
        let (h1, h2) = (HarnessId("h1".into()), HarnessId("h2".into()));
        let first = usage("m", 10, 5, 3, Some(0.5));
        let repair = usage("m", 4, 2, 1, None);
        let other_model = usage("n", 7, 7, 0, None);
        let other_harness = usage("m", 1, 1, 1, Some(0.25));
        let totals = aggregate_usage_by_model([
            (&h1, &first),
            (&h1, &repair),
            (&h1, &other_model),
            (&h2, &other_harness),
        ]);
        let mut want_m = usage("m", 14, 7, 4, Some(0.5));
        want_m.cache_write_tokens = 2;
        want_m.reasoning_tokens = 4;
        assert_eq!(
            totals,
            vec![
                (h1.clone(), want_m),
                (h1, other_model.clone()),
                (h2, other_harness.clone()),
            ]
        );
    }
}
