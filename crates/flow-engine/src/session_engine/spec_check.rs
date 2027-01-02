//! Step checks: the agent node a step names in `check_by` judges the step's output out of the
//! graph once its writers finished. A failed check sends the output back with its findings up
//! to the step's retry cap, then fails the turn into Needs you, YOLO or not (CON-006). A passed
//! check locks the step's protected documents for every other step. Pure: the driver holds the
//! engine's `CompleteTurn` of a checked step, feeds [`CheckEvent`]s here, records each
//! [`SpecCheckAttempt`] and does what the [`CheckEffect`] says.

use std::{collections::BTreeMap, num::NonZeroU32};

use flow_contracts::{
    Blake3Hash, DEFAULT_CHECK_RETRIES, FindingSeverity, FlowTurnDef, FlowValue, MAX_CHECK_RETRIES,
    NodeId, OutputContract, OutputFinding, ProtectedDocumentSnapshot, Session, SpecCheckAttempt,
    StepId, TurnId, documents_of_record_paths,
    tools::{AgentToolName, ToolGrantSet},
};
use serde_json::Value;

use super::state::read_verdict;

/// Where the check of one turn stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckPhase {
    /// The step's writers are working; their output is checked as `attempt`.
    Writing { attempt: NonZeroU32 },
    /// The checker is judging the output as `attempt`.
    Checking {
        attempt: NonZeroU32,
        checker_node_id: NodeId,
    },
    /// The output passed its check (or the step checks nothing): the turn goes on.
    Passed,
    /// Check `attempt` failed with no retry left: the turn failed and waits for a person.
    NeedsYou { attempt: NonZeroU32 },
    /// A person let the output through without a passing check.
    Unchecked,
}

impl CheckPhase {
    /// A turn before its writers first finish.
    pub const START: Self = Self::Writing {
        attempt: NonZeroU32::MIN,
    };
}

/// Something that happened to a turn's check.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(
    windows,
    expect(
        clippy::large_enum_variant,
        reason = "FlowValue is larger on Windows; one event at a time, never stored in bulk"
    )
)]
pub enum CheckEvent {
    /// Every writer of the step finished (the engine would complete the turn).
    WritersFinished,
    /// The checker handed in its verdict.
    Checked {
        verdict: Option<FlowValue>,
        checked_at_utc_ms: i64,
    },
    /// The person answered Needs you with "go on anyway".
    GoOnAnyway,
    /// The person answered Needs you with "revise the step": a fresh set of retries.
    ReviseStep { comment: String },
    /// The checker could not start, or its run failed (a quota, a crash): no verdict, so
    /// nothing was judged. A person decides; it uses no retry and never sends the writers back.
    NotRun { reason: String },
}

/// How the sentence of a check that could not run begins (on the turn and in its
/// `SessionEvent::TurnHeld`), so the store tells it from a failed check after a restart.
pub const CHECK_NOT_RUN: &str = "The check could not run: ";

/// What the step's check needs from the flow and the session at the moment of an event.
#[derive(Clone, Copy, Debug)]
pub struct CheckContext<'a> {
    pub step: &'a FlowTurnDef,
    /// The tools the checker node is granted in the flow.
    pub checker_grants: &'a ToolGrantSet,
    /// The documents the step may protect now ([`protectable_documents`]: its agents'
    /// `OutputContract::Text` files and the exact paths its agent nodes capture, read by the
    /// driver from the flow it runs); only these may be locked.
    pub declared_documents: &'a [String],
    /// The content hash of each document in the session's documents folder, by relative path.
    pub document_hashes: &'a BTreeMap<String, Blake3Hash>,
    pub yolo_enabled: bool,
    /// The documents another step's passed check locked for this step
    /// ([`documents_locked_for`]): the spec it follows and may not change.
    pub locked_documents: &'a [String],
    /// The turn's check stored last, when it is the one before this one in the same series.
    pub previous: Option<&'a SpecCheckAttempt>,
}

/// What the driver does after an event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckEffect {
    /// The step checks nothing: complete the turn as before.
    NoCheck,
    /// Run the checker out of the graph, with `grants` (never `ask_user`).
    RunChecker {
        checker_node_id: NodeId,
        attempt: NonZeroU32,
        grants: ToolGrantSet,
    },
    /// The check passed: record `locked` with the attempt and complete the turn. `dropped`
    /// are protected documents the step's agents no longer declare (or that do not exist),
    /// left unlocked, for the escalation and the run notes to name.
    Lock {
        locked: Vec<ProtectedDocumentSnapshot>,
        dropped: Vec<String>,
    },
    /// Run the step's writers again with `comment` as the revision request.
    Revise { comment: String },
    /// Fail the turn and put the session in Needs you; YOLO never decides it.
    NeedsYou { sentence: String, yolo_held: bool },
    /// The check rejected the work twice in a row for the same reason, and the step follows a
    /// locked spec it may not change ([`CheckContext::locked_documents`]): another revision would
    /// meet the same finding, so the turn waits in Needs you and the person is asked whether to
    /// unlock the spec ([`UNLOCK_THE_SPEC`]) or accept the work ([`ACCEPT_THE_WORK`]).
    AskLockedSpec { sentence: String, findings: String },
    /// Complete the turn without a passing check ([`record_unchecked`]).
    GoOnUnchecked,
}

/// One step of a turn's check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckStep {
    pub phase: CheckPhase,
    /// The check to record (`SessionEvent::SpecChecked`, `SessionTurn::spec_checks`).
    pub attempt: Option<SpecCheckAttempt>,
    pub effect: CheckEffect,
}

/// The event does not fit where the check stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnexpectedCheckEvent {
    pub phase: CheckPhase,
}

/// How the sentence of a check that asked the person about its step's locked spec begins (on the
/// turn and in its `SessionEvent::TurnHeld`), so the store tells the wait after a restart.
pub const LOCKED_SPEC_ASKED: &str = "The spec is locked: ";
/// What the `invocation_id` of the question such a check asks begins with: no CLI run asked it.
pub const LOCKED_SPEC_ASKING: &str = "locked-spec:";

/// The answer that unlocks the spec a step follows, so its writers may change it, and revises.
pub const UNLOCK_THE_SPEC: &str = "Unlock the spec";
/// The answer that lets the step's work through without a passing check.
pub const ACCEPT_THE_WORK: &str = "Accept the work";

/// A finding as two rejections are compared: its document's key and its words in lower case,
/// every run of whitespace one space.
fn finding_key(f: &OutputFinding) -> String {
    let words = f.message.split_whitespace().collect::<Vec<_>>().join(" ");
    let path = f.path.as_deref().map_or_else(String::new, document_key);
    format!("{path}\n{}", words.to_lowercase())
}

/// Whether two failed checks rejected the work for the same reason: the same findings, in any
/// order, as [`finding_key`] reads them.
#[must_use]
pub fn same_rejection(a: &SpecCheckAttempt, b: &SpecCheckAttempt) -> bool {
    let keys = |c: &SpecCheckAttempt| {
        let mut keys: Vec<String> = c.findings.iter().map(finding_key).collect();
        keys.sort();
        keys
    };
    !a.passed && !b.passed && keys(a) == keys(b)
}

/// The question's words when `record` rejected the work of a step that follows a locked spec
/// for the same reason as the check before it ([`CheckEffect::AskLockedSpec`]); `None` otherwise.
fn locked_spec_repeats(
    ctx: &CheckContext<'_>,
    record: &SpecCheckAttempt,
) -> Option<(String, String)> {
    let previous = ctx.previous?;
    let follows = previous.attempt.get().saturating_add(1) == record.attempt.get();
    if ctx.locked_documents.is_empty() || !follows || !same_rejection(previous, record) {
        return None;
    }
    let sentence = format!(
        "{LOCKED_SPEC_ASKED}the check of step '{}' rejected the work twice for the same reason, \
         and the step may not change {}. Unlock the spec, or accept the work.",
        ctx.step.title,
        ctx.locked_documents.join(", ")
    );
    let findings = (record.findings.iter())
        .map(|f| match &f.path {
            Some(path) => format!("{path} — {}", f.message),
            None => f.message.clone(),
        })
        .collect::<Vec<_>>()
        .join("; ");
    Some((sentence, findings))
}

/// How many revisions a failed check of `step` asks for before a person is asked.
#[must_use]
pub fn check_retries(step: &FlowTurnDef) -> u32 {
    step.max_check_retries.map_or(DEFAULT_CHECK_RETRIES, |cap| {
        cap.get().min(MAX_CHECK_RETRIES)
    })
}

/// Rebuilds where a turn's check stands from what the turn stored, after a restart. The last
/// stored attempt rules, because attempt numbers start again at 1 after a person asks for a
/// revision. `unchecked` is `SessionTurn::spec_unchecked` of this turn in this round.
/// `revise_answered_at_utc_ms` is when the person last answered an escalation of this turn with
/// "revise the step" (the stored escalation decision): only an answer given after the last stored
/// attempt starts the writers again, so an older answer never carries past a later set of failed
/// checks, and an answer in the same millisecond waits for a person (fail-safe, CON-006). A check
/// that was running when the daemon stopped, or that stop now cut, resumes as writing: the
/// driver sends [`CheckEvent::WritersFinished`] again and the checker runs once more.
/// `not_run_at_utc_ms` is when a check of this round last could not run ([`CheckEvent::NotRun`]):
/// after the last stored attempt it waits for a person, unless they answered after it.
#[must_use]
pub fn resume_phase(
    step: &FlowTurnDef,
    attempts: &[SpecCheckAttempt],
    unchecked: bool,
    revise_answered_at_utc_ms: Option<i64>,
    not_run_at_utc_ms: Option<i64>,
) -> CheckPhase {
    let phase = judged_phase(step, attempts, unchecked, revise_answered_at_utc_ms);
    let not_run = not_run_at_utc_ms.filter(|at| {
        attempts
            .last()
            .is_none_or(|last| !last.passed && *at >= last.checked_at_utc_ms)
    });
    let Some(at) = not_run else {
        return phase;
    };
    if unchecked {
        return CheckPhase::Unchecked;
    }
    if revise_answered_at_utc_ms.is_some_and(|answered| answered > at) {
        return CheckPhase::START;
    }
    match phase {
        CheckPhase::Writing { attempt }
        | CheckPhase::Checking { attempt, .. }
        | CheckPhase::NeedsYou { attempt } => CheckPhase::NeedsYou { attempt },
        CheckPhase::Passed | CheckPhase::Unchecked => phase,
    }
}

/// [`resume_phase`] from the stored attempts and answers alone.
fn judged_phase(
    step: &FlowTurnDef,
    attempts: &[SpecCheckAttempt],
    unchecked: bool,
    revise_answered_at_utc_ms: Option<i64>,
) -> CheckPhase {
    match attempts.last() {
        None => CheckPhase::START,
        Some(last) if last.passed => CheckPhase::Passed,
        Some(last) if last.attempt.get() <= check_retries(step) => CheckPhase::Writing {
            attempt: last.attempt.saturating_add(1),
        },
        Some(_) if unchecked => CheckPhase::Unchecked,
        Some(last) if revise_answered_at_utc_ms.is_some_and(|at| at > last.checked_at_utc_ms) => {
            CheckPhase::START
        }
        Some(last) => CheckPhase::NeedsYou {
            attempt: last.attempt,
        },
    }
}

/// Folds one event into the check of a turn.
pub fn step_check(
    phase: &CheckPhase,
    event: CheckEvent,
    ctx: &CheckContext<'_>,
) -> Result<CheckStep, UnexpectedCheckEvent> {
    let step = |phase, attempt, effect| CheckStep {
        phase,
        attempt,
        effect,
    };
    match (phase, event) {
        (CheckPhase::Writing { attempt }, CheckEvent::WritersFinished) => {
            Ok(match &ctx.step.check_by {
                None => step(CheckPhase::Passed, None, CheckEffect::NoCheck),
                Some(checker) => step(
                    CheckPhase::Checking {
                        attempt: *attempt,
                        checker_node_id: checker.clone(),
                    },
                    None,
                    CheckEffect::RunChecker {
                        checker_node_id: checker.clone(),
                        attempt: *attempt,
                        grants: checker_grants(ctx.checker_grants),
                    },
                ),
            })
        }
        (
            CheckPhase::Checking {
                attempt,
                checker_node_id,
            },
            CheckEvent::Checked {
                verdict,
                checked_at_utc_ms,
            },
        ) => {
            let record = read_check(
                checker_node_id.clone(),
                *attempt,
                verdict.as_ref(),
                checked_at_utc_ms,
            );
            let retries = check_retries(ctx.step);
            let repeats = locked_spec_repeats(ctx, &record);
            Ok(if record.passed {
                let (locked, dropped) = lock_documents(ctx, checked_at_utc_ms);
                step(
                    CheckPhase::Passed,
                    Some(record),
                    CheckEffect::Lock { locked, dropped },
                )
            } else if let Some((sentence, findings)) = repeats {
                step(
                    CheckPhase::NeedsYou { attempt: *attempt },
                    Some(record),
                    CheckEffect::AskLockedSpec { sentence, findings },
                )
            } else if attempt.get() <= retries {
                let intro = format!(
                    "The check of your output failed (revision {} of {retries}).",
                    attempt.get()
                );
                let comment = findings_comment(&intro, &record);
                step(
                    CheckPhase::Writing {
                        attempt: attempt.saturating_add(1),
                    },
                    Some(record),
                    CheckEffect::Revise { comment },
                )
            } else {
                let sentence = format!(
                    "The check of step '{}' failed {} times; decide whether to revise it or go on anyway.",
                    ctx.step.title,
                    attempt.get()
                );
                step(
                    CheckPhase::NeedsYou { attempt: *attempt },
                    Some(record),
                    CheckEffect::NeedsYou {
                        sentence,
                        yolo_held: ctx.yolo_enabled,
                    },
                )
            })
        }
        (CheckPhase::Checking { attempt, .. }, CheckEvent::NotRun { reason }) => Ok(step(
            CheckPhase::NeedsYou { attempt: *attempt },
            None,
            CheckEffect::NeedsYou {
                sentence: format!("{CHECK_NOT_RUN}{reason}"),
                yolo_held: ctx.yolo_enabled,
            },
        )),
        (CheckPhase::NeedsYou { .. }, CheckEvent::GoOnAnyway) => Ok(step(
            CheckPhase::Unchecked,
            None,
            CheckEffect::GoOnUnchecked,
        )),
        (CheckPhase::NeedsYou { .. }, CheckEvent::ReviseStep { comment }) => Ok(step(
            CheckPhase::START,
            None,
            CheckEffect::Revise { comment },
        )),
        (
            CheckPhase::Writing { .. }
            | CheckPhase::Checking { .. }
            | CheckPhase::Passed
            | CheckPhase::NeedsYou { .. }
            | CheckPhase::Unchecked,
            CheckEvent::WritersFinished
            | CheckEvent::Checked { .. }
            | CheckEvent::GoOnAnyway
            | CheckEvent::ReviseStep { .. }
            | CheckEvent::NotRun { .. },
        ) => Err(UnexpectedCheckEvent {
            phase: phase.clone(),
        }),
    }
}

/// The checker's tools: what its node is granted, but never a question to the person.
fn checker_grants(granted: &ToolGrantSet) -> ToolGrantSet {
    let mut grants = granted.clone();
    grants.tools.retain(|tool| *tool != AgentToolName::AskUser);
    grants
}

/// Reads the checker's verdict. An unreadable verdict fails the check. Findings come from the
/// `findings` list of a JSON verdict: a string, or an object with `message`, the `document`
/// and the `place` in it; every finding is an error. A failed check always carries at least one finding.
fn read_check(
    checker_node_id: NodeId,
    attempt: NonZeroU32,
    verdict: Option<&FlowValue>,
    checked_at_utc_ms: i64,
) -> SpecCheckAttempt {
    let (passed, mut findings) = match read_verdict(verdict) {
        Ok(passed) => (passed, verdict.map_or_default(parse_findings)),
        Err(finding) => (false, vec![finding]),
    };
    if !passed && findings.is_empty() {
        let message = match verdict {
            Some(FlowValue::Text(text)) => text.trim().to_owned(),
            Some(_) | None => "The checker rejected the output without saying why.".to_owned(),
        };
        findings.push(finding(message, None));
    }
    SpecCheckAttempt {
        attempt,
        checker_node_id,
        passed,
        findings,
        checked_at_utc_ms,
    }
}

fn parse_findings(verdict: &FlowValue) -> Vec<OutputFinding> {
    let FlowValue::Json(json) = verdict else {
        return Vec::new();
    };
    let items = json.get("findings").and_then(Value::as_array);
    let text = |item: &Value, keys: &[&str]| {
        keys.iter()
            .find_map(|k| item.get(*k).and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let read = |item: &Value| match item {
        Value::String(message) => Some(finding(message.clone(), None)),
        Value::Object(_) => {
            let message = text(item, &["message"])?;
            let message = match text(item, &["place"]) {
                Some(place) => format!("{place}: {message}"),
                None => message,
            };
            Some(finding(message, text(item, &["document"])))
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => None,
    };
    items.into_iter().flatten().filter_map(read).collect()
}

fn finding(message: String, path: Option<String>) -> OutputFinding {
    OutputFinding {
        severity: FindingSeverity::Error,
        message,
        path,
    }
}

/// The revision request a failed check sends back: `intro`, then each finding with its
/// document and place.
#[must_use]
pub fn findings_comment(intro: &str, check: &SpecCheckAttempt) -> String {
    let mut comment = format!("{intro} Revise it for these findings:");
    for f in &check.findings {
        comment.push_str("\n- ");
        if let Some(path) = &f.path {
            comment.push_str(path);
            comment.push_str(" — ");
        }
        comment.push_str(&f.message);
    }
    comment
}

/// A protected document is a safe relative file path that an agent bound to the step declares
/// in its Text contract's expected files, or that an agent node of the step lists in its
/// `output_globs` as an exact path (no `*`, `?`, `[` or `{`).
///
/// The documents a step may protect: `declared` (its agents' Text files, as
/// [`documents_of_record_paths`] gives them), then each exact safe path among `captured` (its
/// agent nodes' `output_globs`), first seen first, without repeats.
#[must_use]
pub fn protectable_documents<'a>(
    declared: &[String],
    captured: impl IntoIterator<Item = &'a String>,
) -> Vec<String> {
    let text = |files: Vec<String>| OutputContract::Text {
        expected_files: files,
    };
    let captured = text(captured.into_iter().cloned().collect());
    documents_of_record_paths([&text(declared.to_vec()), &captured])
}

/// A document path as the session's documents are keyed: `/`-separated, without empty or `.`
/// parts (`./docs/x.md` is `docs/x.md`).
fn document_key(path: &str) -> String {
    let parts = path
        .trim()
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".");
    parts.collect::<Vec<_>>().join("/")
}

/// The documents a passing check locks: those both listed in the step's
/// `protected_documents` and still declared or captured by its own agents, as they are now,
/// each under the key the session's documents have ([`document_key`]). The others are dropped.
fn lock_documents(
    ctx: &CheckContext<'_>,
    now_utc_ms: i64,
) -> (Vec<ProtectedDocumentSnapshot>, Vec<String>) {
    let (mut locked, mut dropped) = (Vec::new(), Vec::new());
    for path in ctx.step.protected_documents.iter().flatten() {
        let key = document_key(path);
        let declared = (ctx.declared_documents.iter()).any(|d| document_key(d) == key);
        match ctx.document_hashes.get(&key).filter(|_| declared) {
            Some(hash) => locked.push(ProtectedDocumentSnapshot {
                path: key,
                content_hash: hash.clone(),
                step_id: ctx.step.id.clone(),
                locked_at_utc_ms: now_utc_ms,
            }),
            None => dropped.push(path.clone()),
        }
    }
    (locked, dropped)
}

/// The changes `editing_step` made to locked documents that their own step forbids
/// (`forbid_protected_doc_edits`), one finding per document, for the driver to refuse and
/// revert to the snapshot. Any step other than the one that locked a document is refused, an
/// earlier one reached again by a loop-back included. Only the latest snapshot of each path
/// counts (highest `locked_at_utc_ms`, the last listed on a tie): a step that revised and
/// passed again locked its new version. A document that is gone counts as changed. `steps`
/// are the flow's.
#[must_use]
pub fn refused_protected_edits(
    steps: &[FlowTurnDef],
    locked: &[ProtectedDocumentSnapshot],
    editing_step: &StepId,
    document_hashes: &BTreeMap<String, Blake3Hash>,
) -> Vec<OutputFinding> {
    locked_for(steps, locked, editing_step)
        .into_iter()
        .filter(|snap| document_hashes.get(&snap.path) != Some(&snap.content_hash))
        .map(|snap| {
            let message = format!(
                "'{}' was locked when step '{}' passed its check; the change is refused and undone.",
                snap.path, snap.step_id.0
            );
            finding(message, Some(snap.path.clone()))
        })
        .collect()
}

/// The latest snapshot of each locked document that `step` may not change: locked by another
/// step whose rule forbids edits (`forbid_protected_doc_edits`), by path.
fn locked_for<'a>(
    steps: &[FlowTurnDef],
    locked: &'a [ProtectedDocumentSnapshot],
    step: &StepId,
) -> Vec<&'a ProtectedDocumentSnapshot> {
    let forbids = |id: &StepId| {
        steps
            .iter()
            .any(|s| &s.id == id && s.forbid_protected_doc_edits == Some(true))
    };
    let mut latest: BTreeMap<&str, &ProtectedDocumentSnapshot> = BTreeMap::new();
    for snap in locked {
        let newer = latest
            .get(snap.path.as_str())
            .is_none_or(|seen| snap.locked_at_utc_ms >= seen.locked_at_utc_ms);
        if newer {
            latest.insert(&snap.path, snap);
        }
    }
    (latest.into_values())
        .filter(|snap| &snap.step_id != step && forbids(&snap.step_id))
        .collect()
}

/// The paths of the documents `step` may not change, as [`refused_protected_edits`] refuses
/// them, by path.
#[must_use]
pub fn documents_locked_for(
    steps: &[FlowTurnDef],
    locked: &[ProtectedDocumentSnapshot],
    step: &StepId,
) -> Vec<String> {
    (locked_for(steps, locked, step).into_iter())
        .map(|snap| snap.path.clone())
        .collect()
}

/// What the agents of a step are told about the documents locked for it (their paths in the
/// agents' folder), so that neither its builder nor its checker spends a round on changing
/// one; None when no document is locked for it.
#[must_use]
pub fn locked_documents_brief(paths: &[String]) -> Option<String> {
    let names: Vec<String> = paths.iter().map(|p| format!("`{p}`")).collect();
    match names.as_slice() {
        [] => None,
        [one] => Some(format!(
            "Locked document: {one}. An earlier step's check locked it, so this step cannot \
             change it: a change is undone. Do the work and check it against the document as it \
             stands. When the work cannot follow it, say so in your answer, naming the part, \
             instead of changing it or asking for a change to it."
        )),
        [..] => Some(format!(
            "Locked documents: {}. An earlier step's check locked them, so this step cannot \
             change them: a change is undone. Do the work and check it against them as they \
             stand. When the work cannot follow one of them, say so in your answer, naming the \
             document and the part, instead of changing it or asking for a change to it.",
            names.join(", ")
        )),
    }
}

/// Why a card waits for the person after it changed locked documents (`paths`) again once they
/// were put back: its work and the documents disagree, and only the person can say which is
/// right.
#[must_use]
pub fn locked_conflict_sentence(card_code: &str, paths: &[String]) -> String {
    let quoted: Vec<String> = paths.iter().map(|p| format!("'{p}'")).collect();
    let (docs, that, them) = match quoted.as_slice() {
        [] => ("documents".to_owned(), "those documents", "them"),
        [one] => (one.clone(), "that document", "it"),
        [first @ .., last] => (
            format!("{} and {last}", first.join(", ")),
            "those documents",
            "them",
        ),
    };
    format!(
        "Card {card_code} changed the locked {docs} again after it was put back: its work and \
         {that} disagree. Decide which is right, then retry the card: change the card so its \
         work follows {that}, or revise {them} in the step that locked {them}."
    )
}

/// Records that the turn's output went on without a passing check.
#[must_use]
pub fn record_unchecked(mut session: Session, turn_id: &TurnId) -> Session {
    if let Some(turn) = session.turns.iter_mut().find(|t| &t.id == turn_id) {
        turn.spec_unchecked = Some(true);
        session.spec_unchecked = Some(true);
    }
    session
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    type Res = Result<(), Box<dyn std::error::Error>>;
    const DOC: &str = "docs/spec.md";

    fn step(extra: Value) -> Result<FlowTurnDef, serde_json::Error> {
        let mut def = json!({"id": "spec", "order_index": 1, "title": "Spec", "description": ""});
        if let (Some(d), Some(e)) = (def.as_object_mut(), extra.as_object()) {
            d.extend(e.clone());
        }
        serde_json::from_value(def)
    }

    fn hashes(hex: &str) -> BTreeMap<String, Blake3Hash> {
        BTreeMap::from([(DOC.to_owned(), Blake3Hash::new(hex.repeat(64)))])
    }

    fn run(
        step: &FlowTurnDef,
        yolo: bool,
        events: Vec<CheckEvent>,
    ) -> Result<Vec<CheckStep>, String> {
        run_from(step, yolo, CheckPhase::START, events)
    }

    fn run_from(
        step: &FlowTurnDef,
        yolo: bool,
        mut phase: CheckPhase,
        events: Vec<CheckEvent>,
    ) -> Result<Vec<CheckStep>, String> {
        let grants = ToolGrantSet {
            tools: vec![AgentToolName::AskUser, AgentToolName::SubmitOutput],
            ..ToolGrantSet::default()
        };
        let declared = vec![DOC.to_owned()];
        // Exists, but the step's agents no longer declare it.
        let mut docs = hashes("a");
        docs.insert("docs/old.md".to_owned(), Blake3Hash::new("c".repeat(64)));
        let ctx = CheckContext {
            step,
            checker_grants: &grants,
            declared_documents: &declared,
            document_hashes: &docs,
            yolo_enabled: yolo,
            locked_documents: &[],
            previous: None,
        };
        let mut steps = Vec::new();
        for event in events {
            let next = step_check(&phase, event, &ctx).map_err(|e| format!("{e:?}"))?;
            phase = next.phase.clone();
            steps.push(next);
        }
        Ok(steps)
    }

    fn checked(verdict: Value) -> CheckEvent {
        CheckEvent::Checked {
            verdict: Some(FlowValue::Json(verdict)),
            checked_at_utc_ms: 7,
        }
    }

    fn rejected() -> CheckEvent {
        checked(json!({"verdict": "rejected", "findings": [
            {"document": DOC, "place": "Acceptance criteria", "message": "Not measurable"}]}))
    }

    /// Writers then failed checks until the cap of `step` is used up.
    fn exhaust(retries: u32) -> Vec<CheckEvent> {
        (0..=retries)
            .flat_map(|_| [CheckEvent::WritersFinished, rejected()])
            .collect()
    }

    #[test]
    fn a_step_may_protect_its_declared_files_and_the_exact_paths_its_nodes_capture() {
        let declared = vec!["docs/architecture.md".to_owned()];
        let captured = [
            "docs/product-spec.md",
            "notes/*.md",
            "../out.md",
            "docs/architecture.md",
        ]
        .map(str::to_owned);
        let may = protectable_documents(&declared, &captured);
        assert_eq!(may, ["docs/architecture.md", "docs/product-spec.md"]);
        // A pattern's match and a path nobody captures stay out.
        assert!(
            !may.contains(&"notes/a.md".to_owned()) && !may.contains(&"docs/spec.md".to_owned())
        );
    }

    #[test]
    fn pass_runs_the_checker_without_ask_user_and_locks_declared_documents() -> Res {
        let none = run(&step(json!({}))?, false, vec![CheckEvent::WritersFinished])?;
        assert_eq!(none[0].effect, CheckEffect::NoCheck);
        let checked_step = step(json!({"check_by": "checker",
            "protected_documents": [DOC, "docs/old.md"]}))?;
        let steps = run(
            &checked_step,
            false,
            vec![CheckEvent::WritersFinished, checked(json!("approved"))],
        )?;
        let CheckEffect::RunChecker {
            checker_node_id,
            grants,
            ..
        } = &steps[0].effect
        else {
            return Err("no checker run".into());
        };
        assert_eq!(checker_node_id.0, "checker");
        assert_eq!(grants.tools, vec![AgentToolName::SubmitOutput]);
        assert!(steps[1].attempt.as_ref().is_some_and(|a| a.passed));
        let CheckEffect::Lock { locked, dropped } = &steps[1].effect else {
            return Err("no lock".into());
        };
        assert_eq!(
            (
                locked.len(),
                locked[0].path.as_str(),
                locked[0].locked_at_utc_ms
            ),
            (1, DOC, 7)
        );
        assert_eq!(dropped, &vec!["docs/old.md".to_owned()]);
        Ok(())
    }

    #[test]
    fn a_protected_path_written_with_a_leading_dot_is_locked_under_the_documents_key() -> Res {
        assert_eq!(document_key(" ./docs/./spec.md "), DOC);
        let s = step(json!({"check_by": "checker", "protected_documents": ["./docs/spec.md"]}))?;
        let events = vec![CheckEvent::WritersFinished, checked(json!("approved"))];
        let steps = run(&s, false, events)?;
        let CheckEffect::Lock { locked, dropped } = &steps[1].effect else {
            return Err("no lock".into());
        };
        let paths: Vec<&str> = locked.iter().map(|l| l.path.as_str()).collect();
        assert_eq!((paths, dropped.len()), (vec![DOC], 0));
        Ok(())
    }

    #[test]
    fn failed_checks_retry_up_to_the_cap_with_document_and_place_findings() -> Res {
        for (cap, retries) in [(None, DEFAULT_CHECK_RETRIES), (Some(1), 1)] {
            let s = step(json!({"check_by": "checker", "max_check_retries": cap}))?;
            let steps = run(&s, false, exhaust(retries))?;
            let revisions: Vec<&String> = steps
                .iter()
                .filter_map(|st| {
                    if let CheckEffect::Revise { comment } = &st.effect {
                        Some(comment)
                    } else {
                        None
                    }
                })
                .collect();
            assert_eq!(revisions.len() as u32, retries, "cap {cap:?}");
            assert!(revisions[0].contains("docs/spec.md — Acceptance criteria: Not measurable"));
            let attempts: Vec<u32> = steps
                .iter()
                .filter_map(|st| st.attempt.as_ref())
                .map(|a| a.attempt.get())
                .collect();
            assert_eq!(attempts, (1..=retries + 1).collect::<Vec<_>>());
            assert!(matches!(
                steps.last().map(|s| &s.effect),
                Some(CheckEffect::NeedsYou { .. })
            ));
        }
        Ok(())
    }

    #[test]
    fn exhausted_check_waits_for_a_person_even_with_yolo() -> Res {
        let s = step(json!({"check_by": "checker", "max_check_retries": 1}))?;
        for yolo in [false, true] {
            let steps = run(&s, yolo, exhaust(1))?;
            let last = steps.last().ok_or("no step")?;
            assert!(matches!(last.phase, CheckPhase::NeedsYou { .. }));
            assert!(
                matches!(&last.effect, CheckEffect::NeedsYou { yolo_held, .. } if *yolo_held == yolo)
            );
            // Nothing but a person's answer moves it on.
            let mut events = exhaust(1);
            events.push(CheckEvent::WritersFinished);
            assert!(run(&s, yolo, events).is_err());
        }
        Ok(())
    }

    #[test]
    fn go_on_anyway_records_spec_unchecked() -> Res {
        let s = step(json!({"check_by": "checker", "max_check_retries": 1}))?;
        let mut events = exhaust(1);
        events.push(CheckEvent::GoOnAnyway);
        let last = run(&s, true, events)?.pop().ok_or("no step")?;
        assert_eq!(
            (last.phase, last.effect),
            (CheckPhase::Unchecked, CheckEffect::GoOnUnchecked)
        );
        let session: Session = serde_json::from_value(json!({"id":"ses_1","project_id":null,
            "project_name":"A","title":"T","brief":"","status":"NeedsYou","yolo_enabled":true,
            "delivered_round":0,"current_round":1,"delivery_policy":"Manual",
            "commit_author_mode":"KeepAgentName","active_turn_id":null,"linked_run_id":null,
            "turns":[{"id":"trn_1","session_id":"ses_1","order_index":1,"round":1,"title":"Spec",
            "requires":"","output_spec":{"requirement":"Required","expected_kind":"Text",
            "description":""},"human_gate":false,"loop_label":null,"status":"Failed",
            "started_at_utc_ms":null,"ended_at_utc_ms":null,"duration_ms":0,
            "tokens":{"input_tokens":0,"output_tokens":0},"agents":[],"outputs":[],
            "conversation":[],"activity":[]}],"cards":[],"timeline":[],"assets":[],
            "created_at_utc_ms":1,"updated_at_utc_ms":2}))?;
        let session = record_unchecked(session, &TurnId::new("trn_1"));
        assert_eq!(session.spec_unchecked, Some(true));
        assert_eq!(session.turns[0].spec_unchecked, Some(true));
        Ok(())
    }

    #[test]
    fn revise_step_starts_a_fresh_set_of_retries() -> Res {
        let s = step(json!({"check_by": "checker", "max_check_retries": 1}))?;
        let mut events = exhaust(1);
        events.push(CheckEvent::ReviseStep {
            comment: "Add criteria".to_owned(),
        });
        events.extend([CheckEvent::WritersFinished, rejected()]);
        let steps = run(&s, false, events)?;
        let [.., revise, _, again] = steps.as_slice() else {
            return Err("too few steps".into());
        };
        assert_eq!(
            revise.effect,
            CheckEffect::Revise {
                comment: "Add criteria".to_owned()
            }
        );
        assert_eq!(
            again.attempt.as_ref().map(|a| a.attempt),
            Some(NonZeroU32::MIN)
        );
        assert!(matches!(again.effect, CheckEffect::Revise { .. }));
        Ok(())
    }

    #[test]
    fn another_step_editing_a_locked_document_is_refused_once() -> Res {
        let steps = [
            step(json!({"check_by": "checker", "protected_documents": [DOC],
                "forbid_protected_doc_edits": true}))?,
            step(
                json!({"id": "notes", "check_by": "checker", "protected_documents": ["notes.md"]}),
            )?,
        ];
        let snap = |path: &str, step: &str| ProtectedDocumentSnapshot {
            path: path.to_owned(),
            content_hash: Blake3Hash::new("a".repeat(64)),
            step_id: StepId::from(step),
            locked_at_utc_ms: 1,
        };
        let locked = [
            snap(DOC, "spec"),
            snap(DOC, "spec"),
            snap("notes.md", "notes"),
        ];
        let build = StepId::from("build");
        let edited = hashes("b");
        let refused = refused_protected_edits(&steps, &locked, &build, &edited);
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].path.as_deref(), Some(DOC));
        for (editor, docs) in [(&build, hashes("a")), (&StepId::from("spec"), edited)] {
            assert!(refused_protected_edits(&steps, &locked, editor, &docs).is_empty());
        }
        // The step revised and passed again: its latest snapshot (b) is the locked version.
        let mut revised = snap(DOC, "spec");
        (revised.content_hash, revised.locked_at_utc_ms) = (Blake3Hash::new("b".repeat(64)), 2);
        for locked in [
            vec![snap(DOC, "spec"), revised.clone()],
            vec![revised, snap(DOC, "spec")],
        ] {
            assert!(refused_protected_edits(&steps, &locked, &build, &hashes("b")).is_empty());
            assert_eq!(
                refused_protected_edits(&steps, &locked, &build, &hashes("a")).len(),
                1
            );
        }
        // Its agents are told what is locked for them; the locking step itself is not.
        assert_eq!(documents_locked_for(&steps, &locked, &build), [DOC]);
        assert!(documents_locked_for(&steps, &locked, &StepId::from("spec")).is_empty());
        let told = locked_documents_brief(&[DOC.to_owned()]).ok_or("no brief")?;
        assert!(
            told.starts_with(&format!("Locked document: `{DOC}`.")),
            "{told}"
        );
        assert!(told.contains("instead of changing it or asking for a change to it"));
        let two = locked_documents_brief(&[DOC.to_owned(), "notes.md".to_owned()]);
        assert!(
            two.is_some_and(|t| t.starts_with(&format!("Locked documents: `{DOC}`, `notes.md`.")))
        );
        assert!(locked_documents_brief(&[]).is_none());
        assert_eq!(
            locked_conflict_sentence("C1", &[DOC.to_owned()]),
            format!(
                "Card C1 changed the locked '{DOC}' again after it was put back: its work and \
                 that document disagree. Decide which is right, then retry the card: change the \
                 card so its work follows that document, or revise it in the step that locked it."
            )
        );
        let both = locked_conflict_sentence("C1", &["a.md".to_owned(), "b.md".to_owned()]);
        assert!(
            both.contains("the locked 'a.md' and 'b.md' again"),
            "{both}"
        );
        Ok(())
    }

    #[test]
    fn resumed_phase_takes_the_same_next_event_as_the_live_one() -> Res {
        let s = step(json!({"check_by": "checker", "max_check_retries": 1}))?;
        let after = |mut events: Vec<CheckEvent>, more: Vec<CheckEvent>| {
            events.extend(more);
            events
        };
        let revise = || CheckEvent::ReviseStep {
            comment: "Add criteria".to_owned(),
        };
        let cases = [
            (vec![], CheckEvent::WritersFinished),
            (
                vec![CheckEvent::WritersFinished, rejected()],
                CheckEvent::WritersFinished,
            ),
            (
                vec![CheckEvent::WritersFinished, checked(json!("approved"))],
                CheckEvent::GoOnAnyway,
            ),
            (exhaust(1), CheckEvent::GoOnAnyway),
            (exhaust(1), revise()),
            (
                after(exhaust(1), vec![CheckEvent::GoOnAnyway]),
                CheckEvent::WritersFinished,
            ),
            (
                after(exhaust(1), vec![revise()]),
                CheckEvent::WritersFinished,
            ),
            (
                after(
                    exhaust(1),
                    vec![revise(), CheckEvent::WritersFinished, rejected()],
                ),
                CheckEvent::WritersFinished,
            ),
            // Revised, then the new set of checks ran out too: a person is asked again.
            (
                after(
                    exhaust(1),
                    vec![
                        revise(),
                        CheckEvent::WritersFinished,
                        rejected(),
                        CheckEvent::WritersFinished,
                        rejected(),
                    ],
                ),
                revise(),
            ),
        ];
        for (events, next) in cases {
            let unchecked = events.contains(&CheckEvent::GoOnAnyway);
            // Every check is stored at 7: a revise answered after the last check is stored
            // later (8), one answered before it earlier (6).
            let is_check = |e: &CheckEvent| matches!(e, CheckEvent::Checked { .. });
            let is_revise = |e: &CheckEvent| matches!(e, CheckEvent::ReviseStep { .. });
            let revise_answered = events.iter().rposition(is_revise).map(|r| {
                if events.iter().rposition(is_check).is_none_or(|c| r > c) {
                    8
                } else {
                    6
                }
            });
            let steps = run(&s, false, events)?;
            let live = steps
                .last()
                .map_or(CheckPhase::START, |st| st.phase.clone());
            let attempts: Vec<SpecCheckAttempt> =
                steps.into_iter().filter_map(|st| st.attempt).collect();
            let rebuilt = resume_phase(&s, &attempts, unchecked, revise_answered, None);
            assert_eq!(rebuilt, live, "{attempts:?}");
            assert_eq!(
                run_from(&s, false, rebuilt, vec![next.clone()]),
                run_from(&s, false, live, vec![next])
            );
        }
        Ok(())
    }

    #[test]
    fn a_check_that_could_not_run_waits_for_a_person_without_using_a_retry() -> Res {
        let s = step(json!({"check_by": "checker", "max_check_retries": 2}))?;
        let not_run = || CheckEvent::NotRun {
            reason: "quota".to_owned(),
        };
        for yolo in [false, true] {
            let events = vec![
                CheckEvent::WritersFinished,
                rejected(),
                CheckEvent::WritersFinished,
                not_run(),
            ];
            let steps = run(&s, yolo, events)?;
            let last = steps.last().ok_or("no step")?;
            let second = NonZeroU32::MIN.saturating_add(1);
            assert_eq!(
                (&last.phase, &last.attempt),
                (&CheckPhase::NeedsYou { attempt: second }, &None)
            );
            assert_eq!(
                last.effect,
                CheckEffect::NeedsYou {
                    sentence: format!("{CHECK_NOT_RUN}quota"),
                    yolo_held: yolo
                }
            );
        }
        // Rebuilt from the store: the attempt it was checking waits, until a person answers.
        let attempts: Vec<SpecCheckAttempt> = run(&s, false, exhaust(0))?
            .into_iter()
            .filter_map(|st| st.attempt)
            .collect();
        let waits = CheckPhase::NeedsYou {
            attempt: NonZeroU32::MIN.saturating_add(1),
        };
        assert_eq!(resume_phase(&s, &attempts, false, None, Some(9)), waits);
        assert_eq!(
            resume_phase(&s, &[], false, None, Some(9)),
            CheckPhase::NeedsYou {
                attempt: NonZeroU32::MIN
            }
        );
        assert_eq!(
            resume_phase(&s, &attempts, true, None, Some(9)),
            CheckPhase::Unchecked
        );
        assert_eq!(
            resume_phase(&s, &attempts, false, Some(10), Some(9)),
            CheckPhase::START
        );
        // A revise given before it, or a check stored after it, leaves the usual phase.
        assert_eq!(resume_phase(&s, &attempts, false, Some(8), Some(9)), waits);
        assert_eq!(
            resume_phase(&s, &attempts, false, None, Some(6)),
            CheckPhase::Writing {
                attempt: NonZeroU32::MIN.saturating_add(1)
            }
        );
        let waiting = run_from(&s, false, waits, vec![CheckEvent::GoOnAnyway])?;
        assert_eq!(waiting[0].effect, CheckEffect::GoOnUnchecked);
        Ok(())
    }

    /// UIFIX wave 6, decision 11: a step that follows a locked spec asks the person once its
    /// check rejected the work twice in a row for the same reason (in other words and order
    /// alike); a different reason, or a step with no locked spec, revises as before.
    #[test]
    fn a_locked_spec_asks_after_the_second_identical_rejection() -> Res {
        let s = step(json!({"check_by": "checker", "max_check_retries": 3}))?;
        let grants = ToolGrantSet::default();
        let locked = [DOC.to_owned()];
        let judge = |n: u32, verdict: Value, locked: &[String], previous| {
            let attempt = NonZeroU32::new(n).ok_or("attempt 0")?;
            let checker_node_id = NodeId::from("checker");
            let phase = CheckPhase::Checking {
                attempt,
                checker_node_id,
            };
            let ctx = CheckContext {
                step: &s,
                checker_grants: &grants,
                declared_documents: &[],
                document_hashes: &BTreeMap::new(),
                yolo_enabled: true,
                locked_documents: locked,
                previous,
            };
            let event = CheckEvent::Checked {
                verdict: Some(FlowValue::Json(verdict)),
                checked_at_utc_ms: 9,
            };
            step_check(&phase, event, &ctx).map_err(|e| format!("{e:?}"))
        };
        let reject = |message: &str| {
            json!({"verdict": "rejected", "findings": [
            {"document": DOC, "message": message}, "Tests are missing"]})
        };
        let first = judge(1, reject("Login  is not covered"), &locked, None)?;
        assert!(
            matches!(first.effect, CheckEffect::Revise { .. }),
            "{first:?}"
        );
        let before = first.attempt.as_ref().ok_or("no attempt")?;
        // The same findings, in other words' case and order: the person is asked.
        let same = json!({"verdict": "rejected", "findings": ["tests are  missing",
            {"document": DOC, "message": "login is not covered"}]});
        let second = judge(2, same.clone(), &locked, Some(before))?;
        assert_eq!(
            second.phase,
            CheckPhase::NeedsYou {
                attempt: NonZeroU32::new(2).ok_or("0")?
            }
        );
        let CheckEffect::AskLockedSpec { sentence, findings } = &second.effect else {
            return Err(format!("not asked: {second:?}").into());
        };
        assert!(
            sentence.contains("twice for the same reason") && sentence.contains(DOC),
            "{sentence}"
        );
        assert!(findings.contains("login is not covered"), "{findings}");
        // Another reason, or no locked spec: the step revises as before.
        let other = judge(2, reject("Logout is not covered"), &locked, Some(before))?;
        assert!(
            matches!(other.effect, CheckEffect::Revise { .. }),
            "{other:?}"
        );
        let free = judge(2, same, &[], Some(before))?;
        assert!(
            matches!(free.effect, CheckEffect::Revise { .. }),
            "{free:?}"
        );
        Ok(())
    }
}
