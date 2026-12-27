//! Pure fallback rules: which typed fallbacks an agent may list, whether a failed or starting
//! attempt moves to one or waits for its CLI, and when a held CLI is tried again. Zero I/O and
//! no clock reads: the daemon passes the facts and the current time.

use flow_contracts::{
    FallbackEntry, FieldValidationError, HarnessCapabilities, HarnessId, HarnessModelDef,
    MAX_FALLBACKS, OutputKind,
};
use flow_contracts::{catalog::LoginProbeStatus, harness::AdapterErrorClass};

/// Share of a plan window's input that makes the optional pre-start check move the work.
pub const PRE_START_WINDOW_PCT: u8 = 95;
/// Wait after a reported reset before the held CLI is tried again.
pub const RESET_GRACE_MS: i64 = 60_000;
/// Waits between tries of a held CLI whose reset time is unknown: 30 min, 1 h, 2 h, then 4 h.
pub const BACKOFF_STEPS_MS: [i64; 4] = [1_800_000, 3_600_000, 7_200_000, 14_400_000];

/// Why a CLI cannot take work for now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitWhy {
    Quota,
    Outage,
    LoginGone,
}

/// What the daemon knows about one harness when it decides.
#[derive(Clone, Debug, PartialEq)]
pub struct FallbackHarnessFacts {
    pub harness_id: HarnessId,
    pub capabilities: HarnessCapabilities,
    pub models: Vec<HarnessModelDef>,
    pub installed: bool,
    pub login: LoginProbeStatus,
    /// The CLI's active limit hold, if any.
    pub held: Option<LimitWhy>,
}

/// What the agent's work needs from any harness it moves to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FallbackNeeds {
    /// The agent may run shell commands: the harness must take permission rules.
    pub shell: bool,
    /// The agent calls Prometheon's agent tools, which reach the CLI over MCP.
    pub agent_tools: bool,
    /// The agent is given MCP servers from the library.
    pub mcp_servers: bool,
}

/// A fallback that passed the checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedFallback {
    pub entry: FallbackEntry,
    /// The model is priced per token, so running it is billed rather than covered by a plan.
    pub billed: bool,
}

/// Which target an agent runs on: its own harness and model, or one of its fallbacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FallbackChoice {
    Primary,
    Entry(usize),
}

/// What happened to the attempt, or that it is about to start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FallbackSignal {
    /// The attempt ended with this adapter error class.
    Failed(AdapterErrorClass),
    /// The CLI reported that its sign-in is gone.
    LoginGone,
    /// The output failed its check.
    CheckFailed,
    /// The loop guard stopped the attempt twice. It moves only this invocation and holds no
    /// CLI; a judge never moves for it.
    Stuck,
    /// The work is about to start. `window_input_pct` is the share of the CLI's plan window
    /// already used, given only when the optional pre-start check is on.
    Starting { window_input_pct: Option<u8> },
}

/// Everything [`decide_fallback_action`] reads.
#[derive(Clone, Copy, Debug)]
pub struct FallbackContext<'a> {
    pub primary_harness: &'a HarnessId,
    pub fallbacks: &'a [FallbackEntry],
    pub current: FallbackChoice,
    pub output_kind: OutputKind,
    pub fallback_when_judging: bool,
    pub needs: FallbackNeeds,
    pub harnesses: &'a [FallbackHarnessFacts],
}

/// What to do with the work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FallbackAction {
    /// Nothing changes: run on the current target, or fail as usual.
    Continue,
    /// Run on another target.
    Switch {
        to: FallbackChoice,
        billed: bool,
        /// The limit that moved it; `None` for a stuck run, which holds nothing.
        why: Option<LimitWhy>,
    },
    /// Wait until the CLI's limit clears.
    Hold { why: LimitWhy },
}

/// A CLI's limit hold, as one `limit_events` row stores it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitHold {
    pub harness_id: HarnessId,
    pub why: LimitWhy,
    pub reset_at_utc_ms: Option<i64>,
    pub next_try_at_utc_ms: i64,
    /// Tries of the held CLI that failed again.
    pub tries: u32,
    pub updated_at_utc_ms: i64,
}

/// One attempt that hit a CLI's limit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitHit {
    pub harness_id: HarnessId,
    pub why: LimitWhy,
    pub reset_at_utc_ms: Option<i64>,
    /// When the attempt started.
    pub started_at_utc_ms: i64,
    /// When it hit the limit.
    pub at_utc_ms: i64,
}

fn field_error(index: usize, code: &str, message: String) -> FieldValidationError {
    FieldValidationError {
        field: format!("fallbacks[{index}]"),
        code: code.to_owned(),
        message,
    }
}

fn missing_capability(needs: FallbackNeeds, caps: &HarnessCapabilities) -> Option<&'static str> {
    if needs.shell && !caps.permission_rules {
        Some("shell")
    } else if needs.agent_tools && !caps.mcp {
        Some("agent tools")
    } else if needs.mcp_servers && !caps.mcp {
        Some("MCP servers")
    } else {
        None
    }
}

fn is_billed(entry: &FallbackEntry, facts: &FallbackHarnessFacts) -> bool {
    facts
        .models
        .iter()
        .any(|m| m.id == entry.model && m.price_per_mtok.is_some())
}

fn facts_for<'a>(
    harnesses: &'a [FallbackHarnessFacts],
    id: &HarnessId,
) -> Option<&'a FallbackHarnessFacts> {
    harnesses.iter().find(|h| &h.harness_id == id)
}

/// Checks an agent's fallbacks: at most [`MAX_FALLBACKS`], each on a known harness that gives
/// what the work needs. Passing entries come back marked billed when priced per token.
///
/// # Errors
/// One [`FieldValidationError`] per refused entry, or one for a list that is too long.
pub fn validate_fallback_entries(
    entries: &[FallbackEntry],
    needs: FallbackNeeds,
    harnesses: &[FallbackHarnessFacts],
) -> Result<Vec<CheckedFallback>, Vec<FieldValidationError>> {
    if entries.len() > MAX_FALLBACKS {
        return Err(vec![FieldValidationError {
            field: "fallbacks".to_owned(),
            code: "too_many_fallbacks".to_owned(),
            message: format!(
                "At most {MAX_FALLBACKS} fallbacks are allowed, got {}",
                entries.len()
            ),
        }]);
    }
    let mut errors = Vec::new();
    let mut checked = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let Some(facts) = facts_for(harnesses, &entry.harness_id) else {
            errors.push(field_error(
                index,
                "unknown_harness",
                format!("Harness '{}' is not known", entry.harness_id.as_str()),
            ));
            continue;
        };
        if let Some(cap) = missing_capability(needs, &facts.capabilities) {
            errors.push(field_error(
                index,
                "incompatible_fallback",
                format!(
                    "Harness '{}' cannot give this agent {cap}",
                    entry.harness_id.as_str()
                ),
            ));
            continue;
        }
        checked.push(CheckedFallback {
            entry: entry.clone(),
            billed: is_billed(entry, facts),
        });
    }
    if errors.is_empty() {
        Ok(checked)
    } else {
        Err(errors)
    }
}

/// The limit an adapter error class means, if it means one. Everything else (a model error,
/// invalid output, a timeout, a cancel) is not a reason to move.
#[must_use]
pub const fn limit_why_for(class: AdapterErrorClass) -> Option<LimitWhy> {
    match class {
        AdapterErrorClass::RateLimit => Some(LimitWhy::Quota),
        AdapterErrorClass::LocalServerUnreachable => Some(LimitWhy::Outage),
        AdapterErrorClass::Timeout
        | AdapterErrorClass::ModelNotFound
        | AdapterErrorClass::ToolServerUnreachable
        | AdapterErrorClass::InvalidOutput
        | AdapterErrorClass::Cancelled
        | AdapterErrorClass::ProviderNotSupported
        | AdapterErrorClass::Stuck
        | AdapterErrorClass::InternalError => None,
    }
}

fn harness_of<'a>(ctx: &FallbackContext<'a>, choice: FallbackChoice) -> Option<&'a HarnessId> {
    match choice {
        FallbackChoice::Primary => Some(ctx.primary_harness),
        FallbackChoice::Entry(i) => ctx.fallbacks.get(i).map(|e| &e.harness_id),
    }
}

/// Decides whether the work moves to another target, waits for its CLI, or goes on. Only a
/// limit (quota, outage, sign-in gone, or a nearly used plan window before start) or a run stuck
/// twice moves work. A judge (`Verdict` output) waits unless `fallback_when_judging`, and never
/// moves when stuck. Candidates are the primary
/// then the fallbacks in order, skipping the current harness and any harness that is missing,
/// signed out, held or unable to give what the work needs.
#[must_use]
pub fn decide_fallback_action(ctx: &FallbackContext<'_>, signal: FallbackSignal) -> FallbackAction {
    let current_harness = harness_of(ctx, ctx.current);
    let why = match signal {
        FallbackSignal::Failed(class) => limit_why_for(class),
        FallbackSignal::LoginGone => Some(LimitWhy::LoginGone),
        FallbackSignal::CheckFailed | FallbackSignal::Stuck => None,
        FallbackSignal::Starting { window_input_pct } => current_harness
            .and_then(|id| facts_for(ctx.harnesses, id))
            .and_then(|f| f.held)
            .or_else(|| {
                window_input_pct
                    .is_some_and(|p| p >= PRE_START_WINDOW_PCT)
                    .then_some(LimitWhy::Quota)
            }),
    };
    let stuck = signal == FallbackSignal::Stuck;
    let judge = ctx.output_kind == OutputKind::Verdict;
    if (why.is_none() && !stuck) || (stuck && judge) {
        return FallbackAction::Continue;
    }
    if let Some(why) = why
        && judge
        && !ctx.fallback_when_judging
    {
        return FallbackAction::Hold { why };
    }
    let candidates = std::iter::once(FallbackChoice::Primary)
        .chain((0..ctx.fallbacks.len()).map(FallbackChoice::Entry));
    for to in candidates {
        let Some(harness) = harness_of(ctx, to) else {
            continue;
        };
        if Some(harness) == current_harness {
            continue;
        }
        let Some(facts) = facts_for(ctx.harnesses, harness) else {
            continue;
        };
        let usable = facts.installed
            && facts.login != LoginProbeStatus::LoggedOut
            && facts.held.is_none()
            && missing_capability(ctx.needs, &facts.capabilities).is_none();
        if usable {
            let billed = match to {
                FallbackChoice::Primary => false,
                FallbackChoice::Entry(i) => {
                    ctx.fallbacks.get(i).is_some_and(|e| is_billed(e, facts))
                }
            };
            return FallbackAction::Switch { to, billed, why };
        }
    }
    why.map_or(FallbackAction::Continue, |why| FallbackAction::Hold { why })
}

/// When a held CLI is tried next: a minute after its reported reset when that is still ahead,
/// otherwise after 30 min, 1 h, 2 h, then every 4 h as `tries` grows.
#[must_use]
pub fn compute_backoff_next_try(reset_at_utc_ms: Option<i64>, tries: u32, now_utc_ms: i64) -> i64 {
    if let Some(reset) = reset_at_utc_ms.filter(|r| *r > now_utc_ms) {
        return reset.saturating_add(RESET_GRACE_MS);
    }
    let step = BACKOFF_STEPS_MS
        .get(usize::try_from(tries).unwrap_or(usize::MAX))
        .or(BACKOFF_STEPS_MS.last())
        .copied()
        .unwrap_or_default();
    now_utc_ms.saturating_add(step)
}

/// Folds a limit hit into the CLI's hold. An attempt that started before the hold was last
/// updated ran at the same time as the one that set it, so it only adds a later reset and does
/// not count as another try; an attempt started after it is a failed try and backs off further.
#[must_use]
pub fn merge_concurrent_limit_hit(existing: Option<&LimitHold>, hit: &LimitHit) -> LimitHold {
    let Some(hold) = existing.filter(|h| h.harness_id == hit.harness_id) else {
        return LimitHold {
            harness_id: hit.harness_id.clone(),
            why: hit.why,
            reset_at_utc_ms: hit.reset_at_utc_ms,
            next_try_at_utc_ms: compute_backoff_next_try(hit.reset_at_utc_ms, 0, hit.at_utc_ms),
            tries: 0,
            updated_at_utc_ms: hit.at_utc_ms,
        };
    };
    let reset_at_utc_ms = hold.reset_at_utc_ms.max(hit.reset_at_utc_ms);
    if hit.started_at_utc_ms < hold.updated_at_utc_ms {
        let next = compute_backoff_next_try(reset_at_utc_ms, hold.tries, hold.updated_at_utc_ms);
        return LimitHold {
            reset_at_utc_ms,
            next_try_at_utc_ms: hold.next_try_at_utc_ms.max(next),
            ..hold.clone()
        };
    }
    let tries = hold.tries.saturating_add(1);
    LimitHold {
        harness_id: hold.harness_id.clone(),
        why: hit.why,
        reset_at_utc_ms: hit.reset_at_utc_ms,
        next_try_at_utc_ms: compute_backoff_next_try(hit.reset_at_utc_ms, tries, hit.at_utc_ms),
        tries,
        updated_at_utc_ms: hit.at_utc_ms,
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        AgentId, AgentOverride, AgentProfile, AgentRuntimeConfig, AgentUiMetadata, FallbackList,
        InvocationBudgets, ModelPrice, OutputContract, OverrideLayer, ToolPermissions,
    };

    use super::*;
    use crate::resolve_agent_fallbacks;

    fn entry(harness: &str, model: &str) -> FallbackEntry {
        FallbackEntry {
            harness_id: HarnessId::from(harness),
            model: model.to_owned(),
            effort: None,
        }
    }

    fn facts(harness: &str, mcp: bool, priced_model: Option<&str>) -> FallbackHarnessFacts {
        FallbackHarnessFacts {
            harness_id: HarnessId::from(harness),
            capabilities: HarnessCapabilities {
                mcp,
                permission_rules: mcp,
                ..HarnessCapabilities::default()
            },
            models: priced_model
                .map(|id| HarnessModelDef {
                    id: id.to_owned(),
                    label: id.to_owned(),
                    efforts: Vec::new(),
                    default_effort: None,
                    price_per_mtok: Some(ModelPrice {
                        input: 1.0,
                        output: 2.0,
                        cached_input: None,
                        source: None,
                        effective_date: None,
                    }),
                    supports_vision: None,
                    local: None,
                    tokenizer: None,
                })
                .into_iter()
                .collect(),
            installed: true,
            login: LoginProbeStatus::LoggedIn,
            held: None,
        }
    }

    #[test]
    fn validation_caps_refuses_incompatible_and_flags_billed() {
        let hs = [
            facts("a", true, None),
            facts("b", false, None),
            facts("c", true, Some("p")),
        ];
        let needs = FallbackNeeds {
            shell: true,
            ..FallbackNeeds::default()
        };
        let four = vec![entry("a", "m"); 4];
        let err = validate_fallback_entries(&four, needs, &hs)
            .err()
            .unwrap_or_default();
        assert_eq!(
            err.first().map(|e| e.code.as_str()),
            Some("too_many_fallbacks")
        );

        let err = validate_fallback_entries(
            &[entry("a", "m"), entry("b", "m"), entry("z", "m")],
            needs,
            &hs,
        )
        .err()
        .unwrap_or_default();
        let codes: Vec<_> = err
            .iter()
            .map(|e| (e.field.as_str(), e.code.as_str()))
            .collect();
        assert_eq!(
            codes,
            [
                ("fallbacks[1]", "incompatible_fallback"),
                ("fallbacks[2]", "unknown_harness")
            ]
        );

        let ok = validate_fallback_entries(&[entry("a", "m"), entry("c", "p")], needs, &hs)
            .unwrap_or_default();
        assert_eq!(
            ok.iter().map(|c| c.billed).collect::<Vec<_>>(),
            [false, true]
        );
    }

    #[test]
    fn decides_by_signal_judging_and_candidate_state() {
        let primary = HarnessId::from("p");
        let list = [entry("x", "m"), entry("y", "m"), entry("z", "m")];
        let mut hs = vec![
            facts("p", true, None),
            facts("x", true, None),
            facts("y", false, None),
            facts("z", true, Some("m")),
        ];
        hs[1].login = LoginProbeStatus::LoggedOut;
        let needs = FallbackNeeds {
            agent_tools: true,
            ..FallbackNeeds::default()
        };
        let ctx = |kind, judging, harnesses| FallbackContext {
            primary_harness: &primary,
            fallbacks: &list,
            current: FallbackChoice::Primary,
            output_kind: kind,
            fallback_when_judging: judging,
            needs,
            harnesses,
        };
        // x is signed out, y cannot give agent tools: z (priced, so billed) is chosen.
        let to_z = FallbackAction::Switch {
            to: FallbackChoice::Entry(2),
            billed: true,
            why: Some(LimitWhy::Quota),
        };
        let code = ctx(OutputKind::Code, false, &hs);
        let cases = [
            (FallbackSignal::Failed(AdapterErrorClass::RateLimit), to_z),
            (
                FallbackSignal::Starting {
                    window_input_pct: Some(95),
                },
                to_z,
            ),
            (
                FallbackSignal::Starting {
                    window_input_pct: Some(94),
                },
                FallbackAction::Continue,
            ),
            (
                FallbackSignal::Failed(AdapterErrorClass::ModelNotFound),
                FallbackAction::Continue,
            ),
            (
                FallbackSignal::Failed(AdapterErrorClass::InvalidOutput),
                FallbackAction::Continue,
            ),
            (FallbackSignal::CheckFailed, FallbackAction::Continue),
            (
                FallbackSignal::Stuck,
                FallbackAction::Switch {
                    to: FallbackChoice::Entry(2),
                    billed: true,
                    why: None,
                },
            ),
        ];
        for (signal, want) in cases {
            assert_eq!(decide_fallback_action(&code, signal), want, "{signal:?}");
        }
        let hold = FallbackAction::Hold {
            why: LimitWhy::LoginGone,
        };
        let judge = ctx(OutputKind::Verdict, false, &hs);
        assert_eq!(
            decide_fallback_action(&judge, FallbackSignal::LoginGone),
            hold
        );
        let judge_moves = ctx(OutputKind::Verdict, true, &hs);
        assert_eq!(
            decide_fallback_action(&judge_moves, FallbackSignal::Stuck),
            FallbackAction::Continue
        );
        assert!(matches!(
            decide_fallback_action(&judge_moves, FallbackSignal::LoginGone),
            FallbackAction::Switch { .. }
        ));

        // Held or missing candidates leave nothing: the work holds.
        let mut gone = hs.clone();
        gone[3].held = Some(LimitWhy::Outage);
        gone.remove(2);
        let none = ctx(OutputKind::Code, false, &gone);
        assert_eq!(
            decide_fallback_action(
                &none,
                FallbackSignal::Failed(AdapterErrorClass::LocalServerUnreachable)
            ),
            FallbackAction::Hold {
                why: LimitWhy::Outage
            }
        );
    }

    #[test]
    fn primary_is_restored_once_its_hold_clears() {
        let primary = HarnessId::from("p");
        let list = [entry("x", "m")];
        let mut hs = vec![facts("p", true, None), facts("x", true, None)];
        hs[0].held = Some(LimitWhy::Quota);
        let start = FallbackSignal::Starting {
            window_input_pct: None,
        };
        let decide = |hs: &[FallbackHarnessFacts]| {
            decide_fallback_action(
                &FallbackContext {
                    primary_harness: &primary,
                    fallbacks: &list,
                    current: FallbackChoice::Primary,
                    output_kind: OutputKind::Text,
                    fallback_when_judging: false,
                    needs: FallbackNeeds::default(),
                    harnesses: hs,
                },
                start,
            )
        };
        assert_eq!(
            decide(&hs),
            FallbackAction::Switch {
                to: FallbackChoice::Entry(0),
                billed: false,
                why: Some(LimitWhy::Quota)
            }
        );
        hs[0].held = None;
        assert_eq!(decide(&hs), FallbackAction::Continue);
    }

    #[test]
    fn backoff_and_concurrent_hits_count_one_try() {
        let min = 60_000;
        assert_eq!(compute_backoff_next_try(Some(10 * min), 0, 0), 11 * min);
        let steps: Vec<_> = (0..6)
            .map(|t| compute_backoff_next_try(Some(0), t, min))
            .collect();
        assert_eq!(steps, [31, 61, 121, 241, 241, 241].map(|m| m * min));

        let hit = |started, at, reset| LimitHit {
            harness_id: HarnessId::from("p"),
            why: LimitWhy::Quota,
            reset_at_utc_ms: reset,
            started_at_utc_ms: started,
            at_utc_ms: at,
        };
        let first = merge_concurrent_limit_hit(None, &hit(0, 100, None));
        assert_eq!((first.tries, first.next_try_at_utc_ms), (0, 100 + 30 * min));
        // A run that was already going when the hold was set adds no try.
        let same = merge_concurrent_limit_hit(Some(&first), &hit(50, 200, None));
        assert_eq!(same, first);
        // A try started after the hold that fails again backs off further.
        let again = merge_concurrent_limit_hit(
            Some(&first),
            &hit(first.next_try_at_utc_ms, first.next_try_at_utc_ms + 5, None),
        );
        assert_eq!(
            (again.tries, again.next_try_at_utc_ms),
            (1, first.next_try_at_utc_ms + 5 + 60 * min)
        );
    }

    #[test]
    fn override_fallbacks_win_over_the_agent() -> Result<(), String> {
        let agent_list = FallbackList::new(vec![entry("x", "m")])?;
        let profile = AgentProfile {
            id: AgentId::from("a"),
            project_id: None,
            name: "A".to_owned(),
            role: "R".to_owned(),
            avatar_cas_hash: None,
            runtime: AgentRuntimeConfig::CliHarness {
                provider: HarnessId::from("p"),
                model: "m".to_owned(),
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
            output_contract: OutputContract::Any,
            budgets: InvocationBudgets {
                timeout_secs: std::num::NonZeroU32::MIN,
                max_turns: None,
                max_consults: None,
            },
            ui_meta: Some(AgentUiMetadata {
                fallbacks: Some(agent_list.clone()),
                ..AgentUiMetadata::default()
            }),
            loop_guard: None,
            created_at_utc_ms: 0,
            updated_at_utc_ms: 0,
            archived_at_utc_ms: None,
            deleted_at_utc_ms: None,
        };
        let project_list = FallbackList::new(vec![entry("y", "m")])?;
        let project = AgentOverride {
            fallbacks: Some(project_list.clone()),
            fallback_when_judging: Some(true),
            ..AgentOverride::default()
        };
        let node = AgentOverride::default();
        let got = resolve_agent_fallbacks(
            &profile,
            &[
                (OverrideLayer::Project, &project),
                (OverrideLayer::FlowNode, &node),
            ],
        );
        assert_eq!(
            (got.fallbacks, got.fallback_when_judging),
            (project_list, true)
        );
        let own = resolve_agent_fallbacks(&profile, &[]);
        assert_eq!(
            (own.fallbacks, own.fallback_when_judging),
            (agent_list, false)
        );
        Ok(())
    }
}
