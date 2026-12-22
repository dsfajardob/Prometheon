//! Pure proposal rules of the coach (FTR-COACH): a review agent's untrusted reply read into
//! proposals (bounded in size and count, each checked alone, the value before always read from
//! the definitions passed in), one value patched in and back, the diff and the impact. No I/O.

use std::num::NonZeroU32;

use flow_contracts::{
    AgentId, AgentOverride, AgentProfile, AgentRuntimeConfig, EffortId, FlowGraph, FlowId,
    ImpactRecord, NodeId, NodeKind, Proposal, ProposalImpact, ProposalLimit, ProposalStatus,
    ProposalTarget, RunId,
};
use serde::Deserialize;

use crate::{
    MIN_RUNS_FOR_STATS, adds_hidden_char, collect_secret_pattern_hits, lab_review::ReviewSnapshot,
    prompt_lab::is_unsafe_id,
};

/// The largest reply read at all, in bytes; it bounds every value in it too.
pub const MAX_REPLY_BYTES: usize = 256 * 1024;
/// The most proposals read from one reply; the rest are left out with one reason.
pub const MAX_PROPOSALS: usize = 20;
/// The most characters kept of a proposal's reason.
pub const MAX_REASON_CHARS: usize = 2_000;
/// Unchanged lines shown around each change of a diff.
const DIFF_CONTEXT_LINES: usize = 3;
/// The largest table the line diff builds; past it, equal lines are matched in order.
const MAX_DIFF_CELLS: usize = 1_000_000;

/// One checked proposal, ready to be stored as pending.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProposalDraft {
    pub target: ProposalTarget,
    /// Read from the snapshot; `None` when the setting is not set.
    pub before: Option<String>,
    pub proposed: String,
    /// From `before` to `proposed`, as [`render_proposal_diff`] writes it.
    pub diff: String,
    pub reason: String,
    /// The cited runs that are in the reviewed record, in its order, each once.
    pub run_ids: Vec<RunId>,
}

/// A copy of the one definition a proposal changes, with the change made.
#[derive(Clone, Debug, PartialEq)]
pub enum PatchedDefinition {
    Agent(Box<AgentProfile>),
    Flow(Box<FlowGraph>),
}

/// One invocation behind a proposal's target, as the impact counts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImpactSample {
    pub started_at_utc_ms: i64,
    pub succeeded: bool,
    pub output_refused: bool,
    pub stuck: bool,
    pub moved: bool,
}

/// Why a reply, a proposal or a change was not taken, in words a user reads. A target is named
/// only once it is known to exist, so no text of the reply reaches the words.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProposalRefusal {
    #[error("The review's reply is larger than {} KB, so none of it was read.", MAX_REPLY_BYTES / 1024)]
    ReplyTooLarge,
    #[error("The review's reply was not the one JSON object asked for, so no proposal was read.")]
    ReplyNotReadable,
    #[error(
        "The review made {count} proposals; only the first {} were read.",
        MAX_PROPOSALS
    )]
    TooManyProposals { count: usize },
    #[error("Proposal {} was left out: it needs a target, a proposed value and a reason.", .0 + 1)]
    Malformed(usize),
    #[error("A proposal for {} was left out: it names an agent, flow, node or talk line that does not exist here.", parts(.0).0.0)]
    NoSuchTarget(ProposalTarget),
    #[error("The proposal for {} was left out: that definition has no such setting.", label(.0))]
    NotSettable(ProposalTarget),
    #[error("The proposal for {} was left out: the review already proposed a change to it.", label(.0))]
    DuplicateTarget(ProposalTarget),
    #[error("The proposal for {} changes nothing.", label(.0))]
    NoChange(ProposalTarget),
    #[error("The proposal for {} is empty.", label(.0))]
    EmptyValue(ProposalTarget),
    #[error("The proposal for {} must be a whole number from {min} to {}, in digits.", label(.target), u32::MAX)]
    OutOfRange { target: ProposalTarget, min: u32 },
    #[error("The proposal for {} is not an id a CLI takes as written: an id never starts with '-' or holds spaces, and an effort is in small letters.", label(.0))]
    UnsafeId(ProposalTarget),
    #[error("The proposal for {} holds text that looks like a key or password ({pattern}).", label(.target))]
    Secret {
        target: ProposalTarget,
        pattern: String,
    },
    #[error("The proposal for {} holds a hidden character that the comparison does not show.", label(.0))]
    HiddenCharacter(ProposalTarget),
    #[error("The proposal for {} holds a control character, which is not written into a definition.", label(.0))]
    ControlCharacter(ProposalTarget),
    #[error("The proposal for {} was left out: the limits of a program agent shared by every project are not changed here.", label(.0))]
    ProgramLimit(ProposalTarget),
    #[error("The change to {} was not undone: the setting was changed since it was accepted.", label(.0))]
    Changed(ProposalTarget),
    #[error("This proposal was not accepted, so there is nothing to undo.")]
    NotAccepted,
}

/// The reply shape the review prompt asks for. Entries are checked one by one.
#[derive(Deserialize)]
struct ReplyWire {
    proposals: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct ProposalWire {
    target: ProposalTarget,
    proposed: Proposed,
    reason: String,
    #[serde(default)]
    run_ids: Vec<RunId>,
}

/// A proposed value as text, or a limit sent as a JSON number (read as its digits).
#[derive(Deserialize)]
#[serde(untagged)]
enum Proposed {
    Text(String),
    Number(serde_json::Number),
}

/// The reply inside one code fence around all of it (with or without `json`), else as it is.
fn unfenced(reply: &str) -> &str {
    let inner = reply
        .strip_prefix("```")
        .and_then(|r| r.strip_suffix("```"));
    let Some((tag, body)) = inner.and_then(|i| i.split_once('\n')) else {
        return reply;
    };
    if matches!(tag.trim(), "" | "json") && !body.contains("```") {
        body
    } else {
        reply
    }
}

/// Reads a review agent's reply: exactly one JSON object `{"proposals": [...]}` (whitespace and
/// one code fence around all of it allowed; prose is no reply). Each proposal becomes a draft or a
/// refusal on its own; a reply too large or of another shape gives no draft and one refusal.
/// Cited runs that are not in `digest_runs` are dropped.
#[must_use]
pub fn parse_and_validate_proposals(
    reply: &str,
    snapshot: &ReviewSnapshot<'_>,
    digest_runs: &[RunId],
) -> (Vec<ProposalDraft>, Vec<ProposalRefusal>) {
    if reply.len() > MAX_REPLY_BYTES {
        return (Vec::new(), vec![ProposalRefusal::ReplyTooLarge]);
    }
    let Ok(wire) = serde_json::from_str::<ReplyWire>(unfenced(reply.trim())) else {
        return (Vec::new(), vec![ProposalRefusal::ReplyNotReadable]);
    };
    let (mut drafts, mut refusals) = (Vec::new(), Vec::new());
    if wire.proposals.len() > MAX_PROPOSALS {
        let count = wire.proposals.len();
        refusals.push(ProposalRefusal::TooManyProposals { count });
    }
    for (index, entry) in wire.proposals.into_iter().take(MAX_PROPOSALS).enumerate() {
        match draft(index, entry, snapshot, digest_runs, &drafts) {
            Ok(draft) => drafts.push(draft),
            Err(refusal) => refusals.push(refusal),
        }
    }
    (drafts, refusals)
}

fn draft(
    index: usize,
    entry: serde_json::Value,
    snapshot: &ReviewSnapshot<'_>,
    digest_runs: &[RunId],
    taken: &[ProposalDraft],
) -> Result<ProposalDraft, ProposalRefusal> {
    use ProposalRefusal::Malformed;
    let wire: ProposalWire = serde_json::from_value(entry).map_err(|_| Malformed(index))?;
    let reason: String = wire.reason.trim().chars().take(MAX_REASON_CHARS).collect();
    if reason.is_empty() {
        return Err(Malformed(index));
    }
    let target = wire.target;
    let proposed = match wire.proposed {
        Proposed::Text(text) => text,
        Proposed::Number(n) if matches!(target, ProposalTarget::Limit { .. }) => n.to_string(),
        Proposed::Number(_) => return Err(Malformed(index)),
    };
    let before = target_value(&target, snapshot)?;
    if taken.iter().any(|d| d.target == target) {
        return Err(ProposalRefusal::DuplicateTarget(target));
    }
    if program_limit(&target, snapshot) {
        return Err(ProposalRefusal::ProgramLimit(target));
    }
    patch(&target, Some(&proposed), snapshot, true)?;
    if adds_hidden_char("", &reason) {
        return Err(ProposalRefusal::HiddenCharacter(target));
    }
    if let Some(pattern) = collect_secret_pattern_hits(&reason).into_iter().next() {
        return Err(ProposalRefusal::Secret { target, pattern });
    }
    let cited = digest_runs.iter().filter(|id| wire.run_ids.contains(id));
    Ok(ProposalDraft {
        run_ids: cited.cloned().collect(),
        diff: render_proposal_diff(before.as_deref(), &proposed),
        target,
        before,
        proposed,
        reason,
    })
}

/// A limit of a program agent shared by every project, which the agent save refuses.
fn program_limit(target: &ProposalTarget, snapshot: &ReviewSnapshot<'_>) -> bool {
    let (field, Place::Agent(id)) = parts(target) else {
        return false;
    };
    let program = |a: &AgentProfile| matches!(a.runtime, AgentRuntimeConfig::CustomProgram { .. });
    matches!(
        field,
        Field::TIMEOUT | Field::MAX_TURNS | Field::MAX_CONSULTS
    ) && (snapshot.agents.iter()).any(|a| &a.id == id && a.project_id.is_none() && program(a))
}

/// The value `target` holds in the snapshot; `Ok(None)` when the setting is not set (an empty
/// prompt or model, no task on the node, no effort, no purpose, no cap).
///
/// # Errors
/// [`ProposalRefusal::NoSuchTarget`] or [`ProposalRefusal::NotSettable`].
pub fn target_value(
    target: &ProposalTarget,
    snapshot: &ReviewSnapshot<'_>,
) -> Result<Option<String>, ProposalRefusal> {
    let mut definition = definition(target, snapshot)?;
    Ok(slot(target, &mut definition)?.get())
}

/// A copy of the target's definition with `value` written into the one targeted field and every
/// other field as it was; `None` unsets an optional setting.
///
/// # Errors
/// The target is missing or has no such setting, or the value changes nothing, is empty, adds a
/// hidden character, holds a secret pattern, is an unsafe model or effort id, or is a limit out
/// of its range.
pub fn apply_proposal(
    target: &ProposalTarget,
    value: Option<&str>,
    snapshot: &ReviewSnapshot<'_>,
) -> Result<PatchedDefinition, ProposalRefusal> {
    patch(target, value, snapshot, true)
}

/// A copy of the target's definition with the value before written back as it was saved.
///
/// # Errors
/// [`ProposalRefusal::NotAccepted`] unless accepted; [`ProposalRefusal::Changed`] when the target
/// no longer holds the value the acceptance wrote, so a later edit is never overwritten.
pub fn revert_proposal(
    p: &Proposal,
    snapshot: &ReviewSnapshot<'_>,
) -> Result<PatchedDefinition, ProposalRefusal> {
    use ProposalStatus as S;
    let accepted = matches!(p.status, S::Accepted | S::AcceptedAfterEdit);
    let applied = p.applied.as_deref().filter(|_| accepted);
    let applied = applied.ok_or(ProposalRefusal::NotAccepted)?;
    if target_value(&p.target, snapshot)?.as_deref() != Some(applied) {
        return Err(ProposalRefusal::Changed(p.target.clone()));
    }
    patch(&p.target, p.before.as_deref(), snapshot, false)
}

fn patch(
    target: &ProposalTarget,
    value: Option<&str>,
    snapshot: &ReviewSnapshot<'_>,
    check: bool,
) -> Result<PatchedDefinition, ProposalRefusal> {
    let mut definition = definition(target, snapshot)?;
    let slot = slot(target, &mut definition)?;
    let held = slot.get();
    if held.as_deref() == value {
        return Err(ProposalRefusal::NoChange(target.clone()));
    }
    let min = u32::from(!matches!(slot, Slot::OptWhole(_)));
    let field = parts(target).0;
    let target = target.clone();
    if let Some(value) = value.filter(|_| check) {
        if value.trim().is_empty() {
            return Err(ProposalRefusal::EmptyValue(target));
        }
        if adds_hidden_char(held.as_deref().unwrap_or(""), value) {
            return Err(ProposalRefusal::HiddenCharacter(target));
        }
        if value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
        {
            return Err(ProposalRefusal::ControlCharacter(target));
        }
        if let Some(pattern) = collect_secret_pattern_hits(value).into_iter().next() {
            return Err(ProposalRefusal::Secret { target, pattern });
        }
        let id = matches!(field, Field::MODEL | Field::EFFORT) && is_unsafe_id(value);
        if id || (field == Field::EFFORT && value != value.to_ascii_lowercase()) {
            return Err(ProposalRefusal::UnsafeId(target));
        }
    }
    if !slot.set(value) {
        return Err(match value {
            Some(_) => ProposalRefusal::OutOfRange { target, min },
            None => ProposalRefusal::EmptyValue(target),
        });
    }
    Ok(definition)
}

/// Which setting a target names, by the words a user reads for it.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Field(&'static str);

impl Field {
    const SYSTEM_PROMPT: Self = Self("the system prompt");
    const MAIN_PROMPT: Self = Self("the main prompt");
    const MODEL: Self = Self("the model");
    const EFFORT: Self = Self("the effort");
    const TIMEOUT: Self = Self("the time limit in seconds");
    const MAX_TURNS: Self = Self("the turn limit");
    const MAX_CONSULTS: Self = Self("the consult limit");
    const TASK: Self = Self("the task");
    const ROUNDS: Self = Self("the round limit");
    const PURPOSE: Self = Self("the purpose");
    const MESSAGES: Self = Self("the message limit");
}

/// Where the setting a target names lives.
enum Place<'t> {
    Agent(&'t AgentId),
    Node(&'t FlowId, &'t NodeId),
    Line(&'t FlowId, &'t str),
}

fn parts(target: &ProposalTarget) -> (Field, Place<'_>) {
    use ProposalLimit as L;
    use ProposalTarget as T;
    match target {
        T::AgentSystemPrompt { agent_id } => (Field::SYSTEM_PROMPT, Place::Agent(agent_id)),
        T::AgentMainPrompt { agent_id } => (Field::MAIN_PROMPT, Place::Agent(agent_id)),
        T::AgentModel { agent_id } => (Field::MODEL, Place::Agent(agent_id)),
        T::AgentEffort { agent_id } => (Field::EFFORT, Place::Agent(agent_id)),
        T::FlowNodeTask { flow_id, node_id } => (Field::TASK, Place::Node(flow_id, node_id)),
        T::TalkLine {
            flow_id,
            talk_line_id: id,
        } => (Field::PURPOSE, Place::Line(flow_id, id)),
        T::Limit { limit } => match limit {
            L::AgentTimeoutSecs { agent_id } => (Field::TIMEOUT, Place::Agent(agent_id)),
            L::AgentMaxTurns { agent_id } => (Field::MAX_TURNS, Place::Agent(agent_id)),
            L::AgentMaxConsults { agent_id } => (Field::MAX_CONSULTS, Place::Agent(agent_id)),
            L::LoopMaxIterations { flow_id, node_id } => {
                (Field::ROUNDS, Place::Node(flow_id, node_id))
            }
            L::TalkLineMaxMessages {
                flow_id,
                talk_line_id: id,
            } => (Field::MESSAGES, Place::Line(flow_id, id)),
        },
    }
}

fn definition(
    target: &ProposalTarget,
    snapshot: &ReviewSnapshot<'_>,
) -> Result<PatchedDefinition, ProposalRefusal> {
    let found = match parts(target).1 {
        Place::Agent(id) => (snapshot.agents.iter().find(|a| &a.id == id))
            .map(|a| PatchedDefinition::Agent(Box::new(a.clone()))),
        Place::Node(id, _) | Place::Line(id, _) => (snapshot.flows.iter().find(|f| &f.id == id))
            .map(|f| PatchedDefinition::Flow(Box::new(f.clone()))),
    };
    found.ok_or_else(|| ProposalRefusal::NoSuchTarget(target.clone()))
}

/// The one field of a definition a target names.
enum Slot<'d> {
    /// A required text where empty means unset: a prompt or the model.
    Text(&'d mut String),
    OptText(&'d mut Option<String>),
    /// A node's task, inside its optional overrides.
    Task(&'d mut Option<AgentOverride>),
    Effort(&'d mut Option<EffortId>),
    Count(&'d mut NonZeroU32),
    OptCount(&'d mut Option<NonZeroU32>),
    OptWhole(&'d mut Option<u32>),
}

/// A whole number written the one way it prints, so the value read back is the value written.
fn whole(value: &str) -> Option<u32> {
    value.parse().ok().filter(|n: &u32| n.to_string() == value)
}

impl Slot<'_> {
    fn get(&self) -> Option<String> {
        match self {
            Self::Text(text) => Some((**text).clone()).filter(|t| !t.is_empty()),
            Self::OptText(text) => (**text).clone(),
            Self::Task(ov) => ov.as_ref().and_then(|ov| ov.main_prompt.clone()),
            Self::Effort(effort) => effort.as_ref().map(|e| e.as_str().to_owned()),
            Self::Count(n) => Some(n.to_string()),
            Self::OptCount(n) => n.map(|n| n.to_string()),
            Self::OptWhole(n) => n.map(|n| n.to_string()),
        }
    }

    /// Writes `value`; `false` when the field cannot hold it.
    fn set(self, value: Option<&str>) -> bool {
        let text = value.map(str::to_owned);
        let whole = value.map(whole);
        let count = whole.map(|n| n.and_then(NonZeroU32::new));
        match self {
            Self::Text(t) => *t = text.unwrap_or_default(),
            Self::OptText(t) => *t = text,
            Self::Task(ov) => {
                let task = AgentOverride {
                    main_prompt: text,
                    ..ov.take().unwrap_or_default()
                };
                *ov = (task != AgentOverride::default()).then_some(task);
            }
            Self::Effort(effort) => *effort = text.map(EffortId::new),
            Self::Count(n) => return count.flatten().map(|c| *n = c).is_some(),
            Self::OptCount(n) if count != Some(None) => *n = count.flatten(),
            Self::OptWhole(n) if whole != Some(None) => *n = whole.flatten(),
            Self::OptCount(_) | Self::OptWhole(_) => return false,
        }
        true
    }
}

fn slot<'d>(
    target: &ProposalTarget,
    definition: &'d mut PatchedDefinition,
) -> Result<Slot<'d>, ProposalRefusal> {
    use AgentRuntimeConfig::CliHarness as Cli;
    let no_such = || ProposalRefusal::NoSuchTarget(target.clone());
    let (field, place) = parts(target);
    let slot = match (definition, place) {
        (PatchedDefinition::Agent(agent), _) => match (field, &mut agent.runtime) {
            (Field::SYSTEM_PROMPT, Cli { system_prompt, .. }) => Some(Slot::Text(system_prompt)),
            (Field::MAIN_PROMPT, Cli { main_prompt, .. }) => Some(Slot::Text(main_prompt)),
            (Field::MODEL, Cli { model, .. }) => Some(Slot::Text(model)),
            (Field::EFFORT, Cli { effort, .. }) => Some(Slot::Effort(effort)),
            (Field::TIMEOUT, _) => Some(Slot::Count(&mut agent.budgets.timeout_secs)),
            (Field::MAX_TURNS, _) => Some(Slot::OptCount(&mut agent.budgets.max_turns)),
            (Field::MAX_CONSULTS, _) => Some(Slot::OptWhole(&mut agent.budgets.max_consults)),
            _ => None,
        },
        (PatchedDefinition::Flow(flow), Place::Node(_, id)) => {
            let node = flow.nodes.iter_mut().find(|n| &n.id == id);
            match (field, &mut node.ok_or_else(no_such)?.kind) {
                (Field::TASK, NodeKind::Agent { overrides, .. }) => Some(Slot::Task(overrides)),
                (Field::ROUNDS, NodeKind::LoopController { policy }) => {
                    Some(Slot::Count(&mut policy.max_iterations))
                }
                _ => None,
            }
        }
        (PatchedDefinition::Flow(flow), Place::Line(_, id)) => {
            let lines = flow.ui_meta.as_mut().and_then(|m| m.talk_lines.as_mut());
            let line = lines.into_iter().flatten().find(|line| line.id == id);
            match (field, line.ok_or_else(no_such)?) {
                (Field::PURPOSE, line) => Some(Slot::OptText(&mut line.purpose)),
                (Field::MESSAGES, line) => Some(Slot::OptCount(&mut line.max_messages)),
                _ => None,
            }
        }
        (PatchedDefinition::Flow(_), Place::Agent(_)) => None,
    };
    slot.ok_or_else(|| ProposalRefusal::NotSettable(target.clone()))
}

/// What a target sets and where, for a user.
fn label(target: &ProposalTarget) -> String {
    let (field, place) = parts(target);
    let whose = match place {
        Place::Agent(id) => format!("of agent '{id}'"),
        Place::Node(flow, node) => format!("of node '{node}' in flow '{flow}'"),
        Place::Line(flow, line) => format!("of talk line '{line}' in flow '{flow}'"),
    };
    format!("{} {whose}", field.0)
}

/// A unified line diff from `before` (`None`: unset, no lines) to `after`: `@@` hunks with
/// three lines of context and `-`, `+` or space before each line, lines joined by `\n`
/// (`\r\n` reads as `\n`). No file header, colour or time: the same values give the same text.
#[must_use]
pub fn render_proposal_diff(before: Option<&str>, after: &str) -> String {
    let ops = line_ops(&diff_lines(before), &diff_lines(Some(after)));
    let near = |k: usize| {
        let window =
            k.saturating_sub(DIFF_CONTEXT_LINES)..(k + DIFF_CONTEXT_LINES + 1).min(ops.len());
        (ops.get(window).unwrap_or_default().iter()).any(|op| op.0 != ' ')
    };
    let count =
        |ops: &[(char, &str)], s: char| ops.iter().filter(|o| o.0 == ' ' || o.0 == s).count();
    let span = |skipped: usize, len: usize| match len {
        0 => format!("{skipped},0"),
        _ => format!("{},{len}", skipped + 1),
    };
    let (mut out, mut from) = (Vec::new(), 0);
    while let Some(start) = (from..ops.len()).find(|&k| near(k)) {
        from = (start..ops.len()).find(|&k| !near(k)).unwrap_or(ops.len());
        let head = ops.get(..start).unwrap_or_default();
        let hunk = ops.get(start..from).unwrap_or_default();
        let old = span(count(head, '-'), count(hunk, '-'));
        let new = span(count(head, '+'), count(hunk, '+'));
        out.push(format!("@@ -{old} +{new} @@"));
        out.extend(hunk.iter().map(|(tag, line)| format!("{tag}{line}")));
    }
    out.join("\n")
}

fn diff_lines(text: Option<&str>) -> Vec<&str> {
    (text.into_iter().flat_map(|t| t.split('\n')))
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

/// Each line of `a` and `b` tagged kept (space), removed (`-`) or added (`+`), from their longest
/// common subsequence while its table stays under [`MAX_DIFF_CELLS`]; past it, equal lines are
/// matched in order, which is still a correct diff.
fn line_ops<'t>(a: &[&'t str], b: &[&'t str]) -> Vec<(char, &'t str)> {
    let width = b.len() + 1;
    let cells = (a.len() + 1).saturating_mul(width);
    let mut lcs = vec![0_u32; if cells <= MAX_DIFF_CELLS { cells } else { 0 }];
    let cell = |lcs: &[u32], i: usize, j: usize| lcs.get(i * width + j).copied().unwrap_or(0);
    for i in (0..a.len()).rev().filter(|_| cells <= MAX_DIFF_CELLS) {
        for j in (0..b.len()).rev() {
            let value = if a.get(i) == b.get(j) {
                cell(&lcs, i + 1, j + 1) + 1
            } else {
                cell(&lcs, i + 1, j).max(cell(&lcs, i, j + 1))
            };
            if let Some(slot) = lcs.get_mut(i * width + j) {
                *slot = value;
            }
        }
    }
    let (mut ops, mut i, mut j) = (Vec::new(), 0, 0);
    loop {
        let (tag, line, di, dj) = match (a.get(i).copied(), b.get(j).copied()) {
            (Some(x), Some(y)) if x == y => (' ', x, 1, 1),
            (Some(x), Some(_)) if cell(&lcs, i + 1, j) >= cell(&lcs, i, j + 1) => ('-', x, 1, 0),
            (Some(x), None) => ('-', x, 1, 0),
            (Some(_) | None, Some(y)) => ('+', y, 0, 1),
            (None, None) => return ops,
        };
        ops.push((tag, line));
        (i, j) = (i + di, j + dj);
    }
}

/// The invocations behind an accepted proposal counted before and after it, each outcome its
/// own count. Before: started from `since_utc_ms` (the previous change of the same setting;
/// `None`: the start of the record) until `accepted_at_utc_ms`; after: from then until
/// `until_utc_ms` (its undo or the next change of the same setting; `None`: now). Nothing is
/// compared: with fewer runs than `min_runs_threshold` on either side, a screen shows the counts
/// and says not enough runs yet.
#[must_use]
pub fn compute_proposal_impact(
    samples: &[ImpactSample],
    since_utc_ms: Option<i64>,
    accepted_at_utc_ms: i64,
    until_utc_ms: Option<i64>,
) -> ProposalImpact {
    let (mut before, mut after) = (ImpactRecord::default(), ImpactRecord::default());
    for s in samples {
        let at = s.started_at_utc_ms;
        let side = if since_utc_ms.is_some_and(|t| at < t) || until_utc_ms.is_some_and(|t| at >= t)
        {
            continue;
        } else if at < accepted_at_utc_ms {
            &mut before
        } else {
            &mut after
        };
        let add = |n: u32, yes: bool| n.saturating_add(u32::from(yes));
        side.runs = add(side.runs, true);
        side.succeeded = add(side.succeeded, s.succeeded);
        side.outputs_refused = add(side.outputs_refused, s.output_refused);
        side.stuck = add(side.stuck, s.stuck);
        side.fallback_moves = add(side.fallback_moves, s.moved);
    }
    ProposalImpact {
        before,
        after,
        min_runs_threshold: MIN_RUNS_FOR_STATS,
        runs_around: false,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::version_diff::diff_definitions;
    use serde_json::{Value, json};

    type Parts = (Vec<AgentProfile>, Vec<FlowGraph>);

    fn agent(id: &str, runtime: Value) -> AgentProfile {
        serde_json::from_value(
            json!({"id": id, "project_id": null, "name": id, "role": "r",
            "avatar_cas_hash": null, "output_contract": {"kind": "any"}, "runtime": runtime,
            "budgets": {"timeout_secs": 60, "max_turns": null, "max_consults": 2},
            "ui_meta": null, "created_at_utc_ms": 1, "updated_at_utc_ms": 1}),
        )
        .unwrap()
    }

    /// A CLI agent with tools, a custom program, and a flow with a task node (with tools in
    /// its overrides), a bare agent node, a loop and a talk line.
    fn parts() -> Parts {
        let tools = json!({"read": true, "edit": false, "shell": true, "web": false,
            "library_item_ids": ["lib_a"]});
        let cli = json!({"runtime_kind": "cli_harness", "provider": "h1", "model": "m-1",
            "effort": null, "system_prompt": "Be careful.", "main_prompt": "Do it.\nCheck it.",
            "tools": tools});
        let program = json!({"runtime_kind": "custom_program", "source_path": "a.py",
            "approved_hash": null, "recognized_framework": null, "enabled": true});
        let node = |id: &str, kind: Value| {
            json!({"id": id, "label": id, "kind": kind,
            "position": {"x": 0.0, "y": 0.0}, "inputs": [], "outputs": []})
        };
        let policy = json!({"max_iterations": 3, "max_duration_ms": null, "max_loop_tokens": null,
            "max_run_tokens": null, "break_on_quota_warning": false, "until_data": []});
        let flow = json!({"id": "flw_1", "name": "F", "description": "", "edges": [], "nodes": [
            node("n_task", json!({"Agent": {"agent_id": "agt_1", "output_globs": [],
                "overrides": {"main_prompt": "Write it.", "tools": tools}}})),
            node("n_bare", json!({"Agent": {"agent_id": "agt_1", "output_globs": []}})),
            node("n_loop", json!({"LoopController": {"policy": policy}}))],
            "ui_meta": {"turns": [], "is_template": false, "talk_lines": [{"id": "t_1",
                "from_node": "n_task", "to_node": "n_bare", "purpose": "Agree on names."}]}});
        let agents = vec![agent("agt_1", cli), agent("agt_prog", program)];
        (agents, vec![serde_json::from_value(flow).unwrap()])
    }

    fn snap(parts: &Parts) -> ReviewSnapshot<'_> {
        ReviewSnapshot {
            agents: &parts.0,
            flows: &parts.1,
        }
    }

    fn text_of(def: &PatchedDefinition) -> String {
        match def {
            PatchedDefinition::Agent(a) => serde_json::to_string(a),
            PatchedDefinition::Flow(f) => serde_json::to_string(f),
        }
        .unwrap()
    }

    /// `def` in place of the definition it copies: that one as saved, and the new parts.
    fn put(parts: &Parts, def: &PatchedDefinition) -> (String, Parts) {
        let (mut agents, mut flows) = parts.clone();
        let old = match def {
            PatchedDefinition::Agent(new) => {
                let slot = agents.iter_mut().find(|a| a.id == new.id).unwrap();
                PatchedDefinition::Agent(Box::new(std::mem::replace(slot, (**new).clone())))
            }
            PatchedDefinition::Flow(new) => {
                let slot = flows.iter_mut().find(|f| f.id == new.id).unwrap();
                PatchedDefinition::Flow(Box::new(std::mem::replace(slot, (**new).clone())))
            }
        };
        (text_of(&old), (agents, flows))
    }

    fn accepted(target: &ProposalTarget, before: Option<String>, applied: &str) -> Proposal {
        serde_json::from_value(json!({"proposal_id": "prop_1", "review_id": "rev_1",
            "target": target, "before": before, "proposed": applied, "applied": applied,
            "diff": "", "reason": "r", "evidence": {"kind": "experiment", "experiment_id": "lab_1"},
            "author_agent_id": "agt_9", "status": "accepted", "produced_revision": 2,
            "created_at_utc_ms": 1, "accepted_at_utc_ms": 2, "settled_at_utc_ms": 2}))
        .unwrap()
    }

    #[test]
    fn each_target_kind_changes_one_field_and_reverts_byte_for_byte() {
        let parts = parts();
        let rows = json!([
            [{"kind": "agent_system_prompt", "agent_id": "agt_1"}, "Be brief.", "runtime.system_prompt"],
            [{"kind": "agent_main_prompt", "agent_id": "agt_1"}, "Do it.\nTest it.", "runtime.main_prompt"],
            [{"kind": "agent_model", "agent_id": "agt_1"}, "m-2", "runtime.model"],
            [{"kind": "agent_effort", "agent_id": "agt_1"}, "high", "runtime.effort"],
            [{"kind": "limit", "limit": {"kind": "agent_timeout_secs", "agent_id": "agt_1"}}, "120", "budgets.timeout_secs"],
            [{"kind": "limit", "limit": {"kind": "agent_max_turns", "agent_id": "agt_1"}}, "8", "budgets.max_turns"],
            [{"kind": "limit", "limit": {"kind": "agent_max_consults", "agent_id": "agt_1"}}, "0", "budgets.max_consults"],
            [{"kind": "flow_node_task", "flow_id": "flw_1", "node_id": "n_task"}, "Write it twice.",
                "nodes[n_task].kind.Agent.overrides.main_prompt"],
            [{"kind": "flow_node_task", "flow_id": "flw_1", "node_id": "n_bare"}, "Write it.",
                "nodes[n_bare].kind.Agent.overrides"],
            [{"kind": "limit", "limit": {"kind": "loop_max_iterations", "flow_id": "flw_1", "node_id": "n_loop"}}, "5",
                "nodes[n_loop].kind.LoopController.policy.max_iterations"],
            [{"kind": "talk_line", "flow_id": "flw_1", "talk_line_id": "t_1"}, "Agree on the API.",
                "ui_meta.talk_lines[t_1].purpose"],
            [{"kind": "limit", "limit": {"kind": "talk_line_max_messages", "flow_id": "flw_1", "talk_line_id": "t_1"}}, "12",
                "ui_meta.talk_lines[t_1].max_messages"]
        ]);
        for row in rows.as_array().unwrap() {
            let (value, field) = (row[1].as_str().unwrap(), row[2].as_str().unwrap());
            let target: ProposalTarget = serde_json::from_value(row[0].clone()).unwrap();
            let before = target_value(&target, &snap(&parts)).unwrap();
            // The reply's "before" is a lie: the draft reads it from the snapshot.
            let reply = json!({"proposals": [{"target": row[0], "proposed": value,
                "reason": "Why.", "before": "Something else."}]});
            let read = parse_and_validate_proposals(&reply.to_string(), &snap(&parts), &[]);
            assert!(read.1.is_empty(), "{target:?}: {:?}", read.1);
            assert_eq!((&read.0[0].before, &read.0[0].diff[..3]), (&before, "@@ "));

            let patched = apply_proposal(&target, Some(value), &snap(&parts)).unwrap();
            let (original, after) = put(&parts, &patched);
            // The whole definition, tools and permissions included, differs in one field.
            let parse = |text: &str| serde_json::from_str::<Value>(text).unwrap();
            let changed = diff_definitions(&parse(&original), &parse(&text_of(&patched)));
            let fields: Vec<&str> = changed.iter().map(|e| e.field.as_str()).collect();
            assert_eq!(fields, [field], "{target:?}");
            let now = target_value(&target, &snap(&after)).unwrap();
            assert_eq!(now.as_deref(), Some(value), "{target:?}");

            let proposal = accepted(&target, before, value);
            let reverted = revert_proposal(&proposal, &snap(&after)).unwrap();
            assert_eq!(text_of(&reverted), original, "{target:?}");

            // Edited by hand since: the undo refuses and overwrites nothing.
            let edit = if whole(value).is_some() {
                "77"
            } else {
                "edited-by-hand"
            };
            let edited = put(
                &after,
                &apply_proposal(&target, Some(edit), &snap(&after)).unwrap(),
            );
            let stale = revert_proposal(&proposal, &snap(&edited.1));
            assert_eq!(stale, Err(ProposalRefusal::Changed(target.clone())));
            let pending = Proposal {
                status: ProposalStatus::Pending,
                ..proposal
            };
            let refused = revert_proposal(&pending, &snap(&after));
            assert_eq!(refused, Err(ProposalRefusal::NotAccepted));
        }
    }

    #[test]
    fn bad_proposals_are_refused_one_by_one_and_the_good_one_is_kept() {
        let parts = parts();
        let why = "Two runs failed.";
        let sys = json!({"kind": "agent_system_prompt", "agent_id": "agt_1"});
        let limit =
            |kind: &str| json!({"kind": "limit", "limit": {"kind": kind, "agent_id": "agt_1"}});
        let rows = json!([
            [sys, "Sign in with AKIAA1A1A1A1A1A1A1A1 first.", why, "secret"],
            [{"kind": "agent_main_prompt", "agent_id": "agt_1"}, "Do it.\nCheck it.", why, "no_change"],
            [limit("agent_max_turns"), "0", why, "range"],
            [limit("agent_timeout_secs"), "+5", why, "range"],
            [limit("agent_timeout_secs"), "007", why, "range"],
            [limit("agent_max_consults"), "-1", why, "range consults"],
            [limit("agent_max_consults"), "4294967296", why, "range consults"],
            [{"kind": "agent_model", "agent_id": "agt_1"}, "--dangerously-skip", why, "unsafe"],
            [{"kind": "agent_model", "agent_id": "agt_1"}, "m 2", why, "unsafe"],
            [{"kind": "agent_effort", "agent_id": "agt_1"}, "High", why, "unsafe"],
            [{"kind": "agent_model", "agent_id": "agt_gone"}, "m-2", why, "no_such"],
            [{"kind": "flow_node_task", "flow_id": "flw_1", "node_id": "n_gone"}, "Do it.", why, "no_such"],
            [{"kind": "agent_model", "agent_id": "agt_prog"}, "m-2", why, "not_settable"],
            [{"kind": "flow_node_task", "flow_id": "flw_1", "node_id": "n_loop"}, "Do it.", why, "not_settable"],
            [{"kind": "talk_line", "flow_id": "flw_1", "talk_line_id": "t_1"}, "  \n", why, "empty"],
            [{"kind": "context_file", "path": "a.md"}, "x", why, "malformed"],
            [sys, "Be brief.", null, "malformed"],
            [sys, "Be brief.", "Use ghp_A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8.", "secret"],
            [sys, "Be brief.", why, "kept"],
            [sys, "Be very brief.", why, "duplicate"]
        ]);
        let rows = rows.as_array().unwrap();
        let entries: Vec<Value> = (rows.iter())
            .map(|r| json!({"target": r[0], "proposed": r[1], "reason": r[2]}))
            .collect();
        let reply = json!({ "proposals": entries }).to_string();
        let (drafts, refusals) = parse_and_validate_proposals(&reply, &snap(&parts), &[]);
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].proposed, "Be brief.");
        let kind = |r: &ProposalRefusal| match r {
            ProposalRefusal::Secret { .. } => "secret".to_owned(),
            ProposalRefusal::NoChange(_) => "no_change".to_owned(),
            ProposalRefusal::OutOfRange { min: 0, .. } => "range consults".to_owned(),
            ProposalRefusal::OutOfRange { .. } => "range".to_owned(),
            ProposalRefusal::UnsafeId(_) => "unsafe".to_owned(),
            ProposalRefusal::NoSuchTarget(_) => "no_such".to_owned(),
            ProposalRefusal::NotSettable(_) => "not_settable".to_owned(),
            ProposalRefusal::EmptyValue(_) => "empty".to_owned(),
            ProposalRefusal::Malformed(_) => "malformed".to_owned(),
            ProposalRefusal::DuplicateTarget(_) => "duplicate".to_owned(),
            ProposalRefusal::HiddenCharacter(_) => "hidden".to_owned(),
            ProposalRefusal::ControlCharacter(_) => "control".to_owned(),
            ProposalRefusal::ProgramLimit(_) => "program".to_owned(),
            ProposalRefusal::ReplyTooLarge
            | ProposalRefusal::ReplyNotReadable
            | ProposalRefusal::TooManyProposals { .. }
            | ProposalRefusal::Changed(_)
            | ProposalRefusal::NotAccepted => format!("{r:?}"),
        };
        let expected = rows
            .iter()
            .filter_map(|r| r[3].as_str())
            .filter(|k| *k != "kept");
        assert_eq!(
            refusals.iter().map(kind).collect::<Vec<_>>(),
            expected.collect::<Vec<_>>()
        );
        // A reason a user reads, never echoing an id the snapshot does not hold.
        for text in refusals.iter().map(ToString::to_string) {
            assert!(text.ends_with('.') && !text.contains("agt_gone"), "{text}");
        }
    }

    #[test]
    fn a_hidden_character_is_refused_unless_the_text_before_already_holds_it() {
        let sys: ProposalTarget =
            serde_json::from_value(json!({"kind": "agent_system_prompt", "agent_id": "agt_1"}))
                .unwrap();
        let refusal = ProposalRefusal::HiddenCharacter(sys.clone());
        let hidden = Err(refusal.clone());
        let parts = parts();
        // Also a variation selector, a blank filler and the grapheme joiner.
        let more = [
            '\u{fe0f}',
            '\u{e0100}',
            '\u{3164}',
            '\u{2800}',
            '\u{034f}',
            '\u{115f}',
        ];
        for c in ['\u{200b}', '\u{e0041}', '\u{feff}', '\u{2028}']
            .into_iter()
            .chain(more)
        {
            let value = format!("Be{c} careful.");
            assert_eq!(
                apply_proposal(&sys, Some(&value), &snap(&parts)),
                hidden,
                "{c:?}"
            );
        }
        let mut joined = parts.clone();
        let mut held = serde_json::to_value(&joined.0[0]).unwrap();
        held["runtime"]["system_prompt"] = json!("Ask the 👩\u{200d}💻 ❤\u{fe0f}.");
        joined.0[0] = serde_json::from_value(held).unwrap();
        let twice = "Ask the 👩\u{200d}💻 ❤\u{fe0f} twice.";
        let kept = apply_proposal(&sys, Some(twice), &snap(&joined));
        assert!(kept.is_ok());
        let added = apply_proposal(
            &sys,
            Some("Ask the \u{200c}👩\u{200d}💻 ❤\u{fe0f}."),
            &snap(&joined),
        );
        assert_eq!(added, hidden);
        // Creation: a proposed value that adds one, and a reason holding any, are not kept.
        let entry = |proposed: &str, reason: &str| json!({"target": sys, "proposed": proposed, "reason": reason});
        let reply = json!({"proposals": [entry("Be\u{200b} brief.", "Two runs failed."),
            entry("Be brief.", "Two runs\u{e0041} failed.")]});
        let (drafts, refusals) =
            parse_and_validate_proposals(&reply.to_string(), &snap(&parts), &[]);
        assert!(drafts.is_empty());
        assert_eq!(refusals, [refusal.clone(), refusal]);
    }

    #[test]
    fn a_number_limit_reads_as_digits_and_what_could_never_be_saved_is_left_out() {
        let parts = parts();
        let limit = |kind: &str, agent: &str| json!({"kind": "limit", "limit": {"kind": kind, "agent_id": agent}});
        let main = json!({"kind": "agent_main_prompt", "agent_id": "agt_1"});
        let entry = |target: &Value, proposed: Value| json!({"target": target, "proposed": proposed, "reason": "Two runs failed."});
        let reply = json!({"proposals": [
            entry(&limit("agent_timeout_secs", "agt_1"), json!(120)),
            entry(&limit("agent_max_turns", "agt_1"), json!(2.5)),
            entry(&main, json!(5)),
            entry(&limit("agent_timeout_secs", "agt_prog"), json!("120")),
            entry(&main, json!("Do it.\u{7}"))]});
        let (drafts, refusals) =
            parse_and_validate_proposals(&reply.to_string(), &snap(&parts), &[]);
        let kept: Vec<_> = drafts.iter().map(|d| d.proposed.as_str()).collect();
        assert_eq!(kept, ["120"]);
        let target = |v: &Value| serde_json::from_value::<ProposalTarget>(v.clone()).unwrap();
        assert!(matches!(&refusals[0], ProposalRefusal::OutOfRange { .. }));
        assert_eq!(
            refusals[1..],
            [
                ProposalRefusal::Malformed(2),
                ProposalRefusal::ProgramLimit(target(&limit("agent_timeout_secs", "agt_prog"))),
                ProposalRefusal::ControlCharacter(target(&main)),
            ]
        );
    }

    #[test]
    fn hostile_replies_never_panic_and_only_the_one_shape_is_read() {
        let parts = parts();
        let read = |reply: &str| parse_and_validate_proposals(reply, &snap(&parts), &[]);
        let good = json!({"target": {"kind": "agent_model", "agent_id": "agt_1"},
            "proposed": "m-2", "reason": "Faster.", "run_ids": ["run_9", "run_x", "run_1"]});
        let one = json!({ "proposals": [good] }).to_string();
        let unreadable = (Vec::new(), vec![ProposalRefusal::ReplyNotReadable]);
        let prose = format!("Here it is: {one}");
        let fenced = format!("```json\n{one}\n```");
        let deep = "[".repeat(100_000);
        // One fence around the whole reply is taken off; prose around it, or two, are not.
        for reply in [fenced.clone(), format!("```\n{one}\n```\n")] {
            assert_eq!(read(&reply).0.len(), 1, "{reply}");
        }
        for reply in [
            &prose,
            &format!("Here it is:\n{fenced}"),
            &format!("{fenced}\n{fenced}"),
            &format!("```js\n{one}\n```"),
            &format!("{one}{one}"),
            "[]",
            r#"{"proposals": 3}"#,
            "",
            &deep,
        ] {
            assert_eq!(
                read(reply),
                unreadable,
                "{}",
                reply.chars().take(40).collect::<String>()
            );
        }
        assert_eq!(
            read(&format!("\n  {one}\n")).0.len(),
            1,
            "whitespace around is fine"
        );
        let huge = format!(
            r#"{{"proposals": [], "pad": "{}"}}"#,
            "é".repeat(MAX_REPLY_BYTES)
        );
        assert_eq!(
            read(&huge),
            (Vec::new(), vec![ProposalRefusal::ReplyTooLarge])
        );

        // Thousands of proposals: only the first ones are read, and the cited runs that are in
        // the record are kept once each, in its order.
        let many = json!({ "proposals": vec![good.clone(); 1500] }).to_string();
        let runs = ["run_1", "run_2", "run_9"].map(RunId::new);
        let (drafts, refusals) = parse_and_validate_proposals(&many, &snap(&parts), &runs);
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].run_ids, ["run_1", "run_9"].map(RunId::new));
        assert_eq!(
            refusals[0],
            ProposalRefusal::TooManyProposals { count: 1500 }
        );
        assert_eq!(
            refusals.len(),
            MAX_PROPOSALS,
            "the note, then a duplicate per repeat"
        );

        // A long reason is cut on a character boundary.
        let mut long = good;
        long["reason"] = json!("é".repeat(MAX_REASON_CHARS + 9));
        let (drafts, _) = read(&json!({ "proposals": [long] }).to_string());
        assert_eq!(drafts[0].reason.chars().count(), MAX_REASON_CHARS);
    }

    #[test]
    fn the_diff_is_unified_and_reads_well_for_one_line_and_long_prompts() {
        assert_eq!(
            render_proposal_diff(Some("m-1"), "m-2"),
            "@@ -1,1 +1,1 @@\n-m-1\n+m-2"
        );
        assert_eq!(render_proposal_diff(None, "high"), "@@ -0,0 +1,1 @@\n+high");
        let lines: Vec<String> = (1..=20).map(|n| format!("Rule {n}.")).collect();
        let mut edited = lines.clone();
        edited[1] = "Rule two.".to_owned();
        edited[16] = "Rule seventeen.".to_owned();
        edited.insert(17, "Rule 17b.".to_owned());
        // Line endings of the saved prompt do not show as changes.
        let diff = render_proposal_diff(Some(&lines.join("\r\n")), &edited.join("\n"));
        let expected = "@@ -1,5 +1,5 @@\n Rule 1.\n-Rule 2.\n+Rule two.\n Rule 3.\n Rule 4.\n \
            Rule 5.\n@@ -14,7 +14,8 @@\n Rule 14.\n Rule 15.\n Rule 16.\n-Rule 17.\n\
            +Rule seventeen.\n+Rule 17b.\n Rule 18.\n Rule 19.\n Rule 20.";
        assert_eq!(diff, expected);
        // Past the table's size the diff is still correct: every line is kept or changed.
        let big: Vec<String> = (0..1500).map(|n| format!("{n}")).collect();
        let diff = render_proposal_diff(Some(&big.join("\n")), &big[1..].join("\n"));
        assert!(
            diff.starts_with("@@ -1,4 +1,3 @@\n-0\n 1\n"),
            "{}",
            &diff[..40]
        );
    }

    #[test]
    fn impact_counts_each_side_apart_and_the_threshold_comes_with_it() {
        let samples: Vec<ImpactSample> = ([10, 20, 30, 40, 50].into_iter())
            .chain((100..200).step_by(10))
            .map(|at| ImpactSample {
                started_at_utc_ms: at,
                succeeded: at % 20 == 0,
                output_refused: at % 20 != 0,
                stuck: at == 30,
                moved: at == 110,
            })
            .collect();
        let record = |r: [u32; 5]| ImpactRecord {
            runs: r[0],
            succeeded: r[1],
            outputs_refused: r[2],
            stuck: r[3],
            fallback_moves: r[4],
        };
        // Above the minimum on both sides; the undo ends the record after.
        let impact = compute_proposal_impact(&samples, None, 100, Some(160));
        assert_eq!(
            (impact.before, impact.after),
            (record([5, 2, 3, 1, 0]), record([6, 3, 3, 0, 1]))
        );
        assert_eq!(impact.min_runs_threshold, MIN_RUNS_FOR_STATS);
        // Below it the counts are still the real ones, never zeros standing for "unknown".
        let early = compute_proposal_impact(&samples, None, 100, Some(130));
        assert_eq!(early.after, record([3, 2, 1, 0, 1]));
        assert!(early.after.runs < early.min_runs_threshold);
        assert_eq!(
            compute_proposal_impact(&samples, None, 100, None)
                .after
                .runs,
            10
        );
        // The previous change of the same setting starts the record before.
        let since = compute_proposal_impact(&samples, Some(30), 100, None);
        assert_eq!(since.before, record([3, 1, 2, 1, 0]));
    }
}
