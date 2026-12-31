//! Pure output contract checks (`OutputCheck`), one zero-sized checker per `OutputKind`.
//!
//! No I/O or clock access: every check judges only [`OutputCheckContext`].
//! Evidence absent from the context is reported as a finding, never assumed.

mod code;
mod verdict_data;

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use flow_contracts::projects_agents::{
    DataFieldDef, DataFieldType, OutputValidationRecord, SubmittedOutput,
};
use flow_contracts::{
    AssetHandle, DATA_FIELD_NAME_MAX_CHARS, DATA_FIELDS_MAX, FindingSeverity, FlowValue,
    OutputCheck, OutputCheckContext, OutputCheckResult, OutputContract, OutputEvidence,
    OutputFinding, OutputKind,
};
use serde_json::{Value, json};

use crate::asset_collection::asset_problem_findings;
use crate::session_engine::routing::{draft_owner, owner_hint};
pub use verdict_data::{
    VERDICT_RULE, answer_approval, answer_verdict, check_consult_answer, is_result_envelope,
    verdict_approval,
};

/// The finding of a code output whose agent made no commit since its run started.
pub const NO_COMMIT_FINDING: &str = "The agent made no commit.";

#[derive(Clone, Copy, Debug, Default)]
pub struct AnyOutputCheck;
#[derive(Clone, Copy, Debug, Default)]
pub struct TextOutputCheck;
#[derive(Clone, Copy, Debug, Default)]
pub struct CodeOutputCheck;
#[derive(Clone, Copy, Debug, Default)]
pub struct DataOutputCheck;
#[derive(Clone, Copy, Debug, Default)]
pub struct VerdictOutputCheck;
#[derive(Clone, Copy, Debug, Default)]
pub struct AssetOutputCheck;
#[derive(Clone, Copy, Debug, Default)]
pub struct CardsOutputCheck;

/// Returns the pure [`OutputCheck`] implementation for `kind`.
#[must_use]
pub fn output_check_for(kind: OutputKind) -> &'static dyn OutputCheck {
    match kind {
        OutputKind::Any => &AnyOutputCheck,
        OutputKind::Text => &TextOutputCheck,
        OutputKind::Code => &CodeOutputCheck,
        OutputKind::Data => &DataOutputCheck,
        OutputKind::Verdict => &VerdictOutputCheck,
        OutputKind::Asset => &AssetOutputCheck,
        OutputKind::Cards => &CardsOutputCheck,
    }
}

/// Returns `true` when `result` contains no error findings.
#[must_use]
pub fn contract_met(result: &OutputCheckResult) -> bool {
    result.passed()
}

/// Checks what an agent handed in through `submit_output` (`None` when it called nothing)
/// against `contract`. Facts only I/O can gather arrive in `evidence`.
#[must_use]
pub fn validate_submission(
    contract: &OutputContract,
    submitted: Option<&SubmittedOutput>,
    mut evidence: OutputEvidence,
    attempt: NonZeroU32,
) -> OutputValidationRecord {
    let expected = contract.kind();
    let delivered = submitted.map(SubmittedOutput::kind);
    let result = match delivered {
        Some(kind) if expected != OutputKind::Any && kind != expected => mismatch(expected, kind),
        Some(_) | None => {
            // Each submitted file must have been found (as an asset) in the working folder.
            let missing: Vec<OutputFinding> = match submitted {
                Some(SubmittedOutput::Asset { paths, .. }) => paths
                    .iter()
                    .filter(|p| !evidence.assets.iter().any(|a| norm(&a.filename) == norm(p)))
                    .map(|p| {
                        err(
                            "Submitted file is not a file inside the working folder.",
                            Some(p.clone()),
                        )
                    })
                    .collect(),
                Some(_) | None => Vec::new(),
            };
            let value = submitted.and_then(|s| match s {
                SubmittedOutput::Text { text } => Some(FlowValue::Text(text.clone())),
                SubmittedOutput::Code { summary } => Some(FlowValue::Text(summary.clone())),
                SubmittedOutput::Verdict { passed, reason } => Some(FlowValue::Json(
                    json!({ "passed": passed, "reason": reason }),
                )),
                SubmittedOutput::Data { value } => Some(FlowValue::Json(value.clone())),
                SubmittedOutput::Cards { cards } => {
                    evidence.card_drafts.clone_from(cards);
                    None
                }
                SubmittedOutput::Asset { .. } => None,
            });
            let mut result = output_check_for(expected).check(&OutputCheckContext {
                contract: contract.clone(),
                value,
                evidence,
            });
            result.findings.extend(missing);
            result
        }
    };
    OutputValidationRecord {
        expected_kind: expected,
        delivered_kind: delivered,
        passed: result.passed(),
        errors: result
            .findings
            .into_iter()
            .filter(|f| f.severity == FindingSeverity::Error)
            .collect(),
        attempt,
    }
}

/// What to do after an output was checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepairDecision {
    Accept,
    /// Ask the same session once more; `message` tells the agent what failed.
    Retry {
        message: String,
    },
    /// The one repair attempt failed too: the step ends with `invalid_output`.
    InvalidOutput {
        errors: Vec<OutputFinding>,
    },
}

/// Allows exactly one same-session repair attempt after a failed first check.
#[must_use]
pub fn decide_repair(record: &OutputValidationRecord) -> RepairDecision {
    if record.passed {
        return RepairDecision::Accept;
    }
    if record.attempt.get() > 1 {
        return RepairDecision::InvalidOutput {
            errors: record.errors.clone(),
        };
    }
    let mut message = format!(
        "Your output does not meet its {:?} contract. Fix this and submit it again:",
        record.expected_kind
    );
    for f in &record.errors {
        use std::fmt::Write as _;
        message.push_str("\n- ");
        message.push_str(&f.message);
        if let Some(path) = &f.path {
            let _ = write!(message, " ({path})");
        }
    }
    RepairDecision::Retry { message }
}

fn err(msg: impl Into<String>, path: Option<String>) -> OutputFinding {
    OutputFinding {
        severity: FindingSeverity::Error,
        message: msg.into(),
        path,
    }
}

fn one(msg: impl Into<String>, path: Option<String>) -> OutputCheckResult {
    OutputCheckResult {
        findings: vec![err(msg, path)],
    }
}

fn mismatch(expected: OutputKind, actual: OutputKind) -> OutputCheckResult {
    one(
        format!("Contract mismatch: expected {expected:?}, got {actual:?}."),
        None,
    )
}

fn norm(path: &str) -> &str {
    path.trim().trim_start_matches("./")
}

fn assets_in(ctx: &OutputCheckContext) -> Vec<&AssetHandle> {
    let mut out: Vec<&AssetHandle> = ctx.evidence.assets.iter().collect();
    if let Some(FlowValue::Asset(h)) = &ctx.value {
        out.push(h);
    }
    out
}

impl OutputCheck for AnyOutputCheck {
    fn kind(&self) -> OutputKind {
        OutputKind::Any
    }

    fn check(&self, ctx: &OutputCheckContext) -> OutputCheckResult {
        if ctx.contract.kind() != OutputKind::Any {
            return mismatch(OutputKind::Any, ctx.contract.kind());
        }
        OutputCheckResult::default()
    }
}

impl OutputCheck for TextOutputCheck {
    fn kind(&self) -> OutputKind {
        OutputKind::Text
    }

    fn check(&self, ctx: &OutputCheckContext) -> OutputCheckResult {
        let OutputContract::Text { expected_files } = &ctx.contract else {
            return mismatch(OutputKind::Text, ctx.contract.kind());
        };
        let assets = assets_in(ctx);
        if expected_files.is_empty() {
            let inline_ok = matches!(&ctx.value, Some(FlowValue::Text(s)) if !s.trim().is_empty());
            if inline_ok || assets.iter().any(|a| a.size_bytes > 0) {
                return OutputCheckResult::default();
            }
            let msg = if ctx.evidence.changed_files.is_empty() {
                "No non-empty text output or file was provided."
            } else {
                "Changed files lack size evidence to verify non-empty text."
            };
            return one(msg, None);
        }

        let mut findings = Vec::new();
        for expected in expected_files {
            let target = norm(expected);
            let mut matching = assets
                .iter()
                .filter(|a| norm(&a.filename) == target)
                .peekable();
            let path = Some(expected.clone());
            if matching.peek().is_some() {
                if !matching.any(|a| a.size_bytes > 0) {
                    findings.push(err("Expected text file is empty.", path));
                }
            } else if ctx.evidence.changed_files.iter().any(|c| norm(c) == target) {
                findings.push(err(
                    "File is listed as changed without size evidence.",
                    path,
                ));
            } else {
                findings.push(err("Expected text file is missing from evidence.", path));
            }
        }
        OutputCheckResult { findings }
    }
}

impl OutputCheck for DataOutputCheck {
    fn kind(&self) -> OutputKind {
        OutputKind::Data
    }

    fn check(&self, ctx: &OutputCheckContext) -> OutputCheckResult {
        let OutputContract::Data {
            json_schema: _,
            fields,
        } = &ctx.contract
        else {
            return mismatch(OutputKind::Data, ctx.contract.kind());
        };
        let Some(val) = &ctx.value else {
            return one("No data value was provided in the output context.", None);
        };
        let FlowValue::Json(value) = val else {
            return one(NOT_AN_OBJECT, None);
        };
        OutputCheckResult {
            findings: data_field_findings(fields.as_deref().unwrap_or_default(), value),
        }
    }
}

const NOT_AN_OBJECT: &str = "Data output must be a JSON object.";

/// What a data output lacks against its declared `fields`: a value that is not a JSON object,
/// a missing required field, or a field of the wrong type (a required field given as `null`
/// included). An optional field that is missing or `null` passes, and so does every field
/// beyond the list: they are kept. Only the first [`DATA_FIELDS_MAX`] fields count, the ones
/// the agent's brief lists. A finding names the field and the type it must have, never the
/// value; the name is cut as the brief cuts it.
#[must_use]
pub fn data_field_findings(fields: &[DataFieldDef], value: &Value) -> Vec<OutputFinding> {
    let Value::Object(map) = value else {
        return vec![err(NOT_AN_OBJECT, None)];
    };
    let mut findings = Vec::new();
    for field in fields.iter().take(DATA_FIELDS_MAX) {
        let name = one_line(&field.name, DATA_FIELD_NAME_MAX_CHARS);
        let message = match map.get(&field.name) {
            None | Some(Value::Null) if !field.required => continue,
            None => format!("Required field '{name}' is missing."),
            Some(v) if !has_field_type(v, field.field_type) => {
                format!(
                    "Field '{name}' must be {}.",
                    field_type_words(field.field_type)
                )
            }
            Some(_) => continue,
        };
        findings.push(err(message, Some(name)));
    }
    findings
}

/// What a value of `field_type` is, in the words of the agent's brief and of a finding.
pub(crate) fn field_type_words(field_type: DataFieldType) -> &'static str {
    match field_type {
        DataFieldType::Number => "a number",
        DataFieldType::Text => "a text string",
        DataFieldType::YesNo => "a boolean",
        DataFieldType::List => "a list",
        DataFieldType::Object => "an object",
        DataFieldType::DateTime => "a date and time like 2026-01-31T09:30:00Z",
        DataFieldType::Assets => "a list of assets",
    }
}

fn has_field_type(value: &Value, field_type: DataFieldType) -> bool {
    match field_type {
        DataFieldType::Number => value.is_number(),
        DataFieldType::Text => value.is_string(),
        DataFieldType::YesNo => value.is_boolean(),
        DataFieldType::List | DataFieldType::Assets => value.is_array(),
        DataFieldType::Object => value.is_object(),
        DataFieldType::DateTime => value.as_str().is_some_and(is_rfc3339),
    }
}

/// `text` as one line of at most `max_chars` characters: each run of line breaks, tabs, other
/// spaces and control characters becomes one space, and both ends are trimmed. A person's text
/// put into a prompt or a finding goes through it, so it cannot add a line of its own.
pub(crate) fn one_line(text: &str, max_chars: usize) -> String {
    let words: Vec<&str> = (text.split(|c: char| c.is_whitespace() || c.is_control()))
        .filter(|word| !word.is_empty())
        .collect();
    let cut: String = words.join(" ").chars().take(max_chars).collect();
    cut.trim_end().to_owned()
}

fn digits(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() {
        return None;
    }
    bytes.iter().try_fold(0u32, |acc, &b| {
        b.is_ascii_digit()
            .then(|| acc.checked_mul(10)?.checked_add(u32::from(b - b'0')))?
    })
}

fn is_rfc3339(s: &str) -> bool {
    let b = s.as_bytes();
    let sep = b.get(4) == Some(&b'-')
        && b.get(7) == Some(&b'-')
        && matches!(b.get(10), Some(&b'T' | &b't'))
        && b.get(13) == Some(&b':')
        && b.get(16) == Some(&b':');
    if !s.is_ascii() || b.len() < 20 || !sep {
        return false;
    }
    let parts = [0..4, 5..7, 8..10, 11..13, 14..16, 17..19].map(|r| b.get(r).and_then(digits));
    let [Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(se)] = parts else {
        return false;
    };
    let leap = (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400);
    let max_d = match mo {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    if d == 0 || d > max_d || h > 23 || mi > 59 || se > 60 {
        return false;
    }
    let mut rest = b.get(19..).unwrap_or_default();
    if let Some(after) = rest.strip_prefix(b".") {
        let n = after.iter().take_while(|c| c.is_ascii_digit()).count();
        if n == 0 {
            return false;
        }
        rest = after.get(n..).unwrap_or_default();
    }
    match rest {
        [b'Z' | b'z'] => true,
        [b'+' | b'-', h1, h2, b':', m1, m2] => matches!(
            (digits(&[*h1, *h2]), digits(&[*m1, *m2])),
            (Some(oh), Some(om)) if oh <= 23 && om <= 59
        ),
        _ => false,
    }
}

impl OutputCheck for VerdictOutputCheck {
    fn kind(&self) -> OutputKind {
        OutputKind::Verdict
    }

    fn check(&self, ctx: &OutputCheckContext) -> OutputCheckResult {
        let OutputContract::Verdict = &ctx.contract else {
            return mismatch(OutputKind::Verdict, ctx.contract.kind());
        };
        let Some(val) = &ctx.value else {
            return one("No verdict value was provided in the output context.", None);
        };
        let ok = match val {
            FlowValue::Text(s) | FlowValue::Json(Value::String(s)) => !s.trim().is_empty(),
            FlowValue::Json(Value::Bool(_)) => true,
            FlowValue::Json(Value::Object(m)) => {
                !m.is_empty()
                    && !matches!(m.get("verdict"), Some(Value::Null))
                    && m.get("verdict")
                        .and_then(Value::as_str)
                        .is_none_or(|s| !s.trim().is_empty())
            }
            FlowValue::Skip
            | FlowValue::Asset(_)
            | FlowValue::Workspace(_)
            | FlowValue::Json(Value::Null | Value::Number(_) | Value::Array(_)) => false,
        };
        if ok {
            OutputCheckResult::default()
        } else {
            one("Verdict output must carry a non-empty verdict value.", None)
        }
    }
}

impl OutputCheck for AssetOutputCheck {
    fn kind(&self) -> OutputKind {
        OutputKind::Asset
    }

    fn check(&self, ctx: &OutputCheckContext) -> OutputCheckResult {
        let OutputContract::Asset { accepted_mimes } = &ctx.contract else {
            return mismatch(OutputKind::Asset, ctx.contract.kind());
        };
        // An asset worker's look: each problem is a finding of its own; the files it accepted
        // count beside the handed-in ones.
        let look = ctx.evidence.asset_output.as_ref();
        if let Some(look) = look.filter(|look| !look.problems.is_empty()) {
            return OutputCheckResult {
                findings: asset_problem_findings(look),
            };
        }
        let mut mimes: Vec<&str> = assets_in(ctx).iter().map(|a| a.mime.as_str()).collect();
        mimes.extend(
            look.into_iter()
                .flat_map(|look| look.files.iter().map(|f| f.mime.as_str())),
        );
        if mimes.is_empty() {
            let msg = if ctx.evidence.changed_files.is_empty() {
                "No produced asset files were provided in output evidence."
            } else {
                "Changed files lack MIME metadata to verify asset contract."
            };
            return one(msg, None);
        }
        let ok = accepted_mimes.is_empty()
            || mimes
                .iter()
                .any(|mime| accepted_mimes.iter().any(|m| mime_ok(mime, m)));
        if ok {
            OutputCheckResult::default()
        } else {
            one(
                format!(
                    "No asset matches accepted MIME ({}).",
                    accepted_mimes.join(", ")
                ),
                None,
            )
        }
    }
}

pub(crate) fn mime_ok(actual: &str, accepted: &str) -> bool {
    let base = |s: &str| s.split(';').next().unwrap_or(s).trim().to_ascii_lowercase();
    let (a, b) = (base(actual), base(accepted));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if b == "*/*" {
        return true;
    }
    if let Some(p) = b.strip_suffix("/*") {
        return a
            .strip_prefix(p)
            .is_some_and(|r| r.starts_with('/') && r.len() > 1);
    }
    a == b
}

impl OutputCheck for CardsOutputCheck {
    fn kind(&self) -> OutputKind {
        OutputKind::Cards
    }

    fn check(&self, ctx: &OutputCheckContext) -> OutputCheckResult {
        let OutputContract::Cards {
            placeholder_note: _,
        } = &ctx.contract
        else {
            return mismatch(OutputKind::Cards, ctx.contract.kind());
        };
        let cards = &ctx.evidence.card_drafts;
        if cards.is_empty() {
            return one("No cards were provided in the output evidence.", None);
        }

        let mut findings = Vec::new();
        let (mut labels, mut ids) = (Vec::with_capacity(cards.len()), BTreeMap::new());
        for (i, c) in cards.iter().enumerate() {
            let fb = format!("cards[{i}]");
            let lbl = match c.code.as_deref().map(str::trim) {
                Some("") => {
                    findings.push(err("Card code must not be empty.", Some(fb.clone())));
                    fb
                }
                Some(code) => {
                    if ids.insert(code.to_owned(), i).is_some() {
                        findings.push(err("Duplicate card code.", Some(code.to_owned())));
                    }
                    code.to_owned()
                }
                None => fb,
            };
            if c.title.trim().is_empty() {
                findings.push(err("Card title must not be empty.", Some(lbl.clone())));
            }
            if c.brief.trim().is_empty() {
                findings.push(err("Card brief must not be empty.", Some(lbl.clone())));
            }
            labels.push(lbl);
        }
        // Each card must reach an owner of its folder at every checked card step (the routes
        // are those tags only), so planning gets its one repair retry instead of leaving a card
        // no one can take.
        for (c, lbl) in cards.iter().zip(&labels) {
            let Some(by_folder) = &ctx.evidence.owner_routes else {
                break;
            };
            let routes = (by_folder.iter())
                .find(|f| f.folder_id == c.folder_id)
                .map_or(&[][..], |f| f.routes.as_slice());
            let named = c.assigned_agent_name.as_deref();
            if draft_owner(&c.tags, named, routes).is_none() {
                let why = match owner_hint(named, routes) {
                    Some(hint) => format!("No owner route of the card's folder takes it. {hint}"),
                    None => "No owner route of the card's folder takes it, whatever its tags."
                        .to_owned(),
                };
                findings.push(err(why, Some(lbl.clone())));
            }
        }

        let mut deps = vec![Vec::new(); cards.len()];
        for (i, c) in cards.iter().enumerate() {
            let lbl = labels.get(i).cloned().unwrap_or_default();
            for dep in &c.depends_on_codes {
                let code = dep.trim();
                if code.is_empty() {
                    findings.push(err("Card dependency must not be empty.", Some(lbl.clone())));
                } else if let Some(&dst) = ids.get(code) {
                    if let Some(adj) = deps.get_mut(i) {
                        adj.push(dst);
                    }
                } else {
                    findings.push(err(
                        format!("Unknown card dependency '{code}'."),
                        Some(lbl.clone()),
                    ));
                }
            }
        }

        let (mut state, mut stack) = (vec![0u8; cards.len()], Vec::new());
        for i in 0..cards.len() {
            if state.get(i) == Some(&0) {
                dfs_cycle(i, &deps, &labels, &mut state, &mut stack, &mut findings);
            }
        }
        OutputCheckResult { findings }
    }
}

fn dfs_cycle(
    u: usize,
    deps: &[Vec<usize>],
    labels: &[String],
    state: &mut [u8],
    stack: &mut Vec<usize>,
    out: &mut Vec<OutputFinding>,
) {
    if let Some(s) = state.get_mut(u) {
        *s = 1;
    }
    stack.push(u);
    if let Some(edges) = deps.get(u) {
        for &v in edges {
            match state.get(v).copied() {
                Some(0) => dfs_cycle(v, deps, labels, state, stack, out),
                Some(1) => {
                    let pos = stack.iter().position(|&n| n == v).unwrap_or(0);
                    let mut chain: Vec<&str> = stack
                        .get(pos..)
                        .unwrap_or_default()
                        .iter()
                        .filter_map(|&n| labels.get(n).map(String::as_str))
                        .collect();
                    if let Some(lbl) = labels.get(v) {
                        chain.push(lbl.as_str());
                        out.push(err(
                            format!("Card cycle: {}.", chain.join(" -> ")),
                            Some(lbl.clone()),
                        ));
                    }
                }
                Some(_) | None => {}
            }
        }
    }
    stack.pop();
    if let Some(s) = state.get_mut(u) {
        *s = 2;
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::projects_agents::DataFieldDef;
    use flow_contracts::{
        AssetKind, Blake3Hash, CardSize, CheckCommandEvidence, GitSnapshot, NodeId, OutputEvidence,
        StructuredCardDraft,
    };
    use serde_json::{Map, json};

    use super::*;

    fn mk_asset(name: &str, mime: &str, size_bytes: u64) -> AssetHandle {
        AssetHandle {
            hash: Blake3Hash::from("0".repeat(64)),
            kind: AssetKind::Text,
            mime: mime.into(),
            size_bytes,
            filename: name.into(),
            producer_node: NodeId::from("a1"),
        }
    }

    type CardRow<'a> = (&'a str, &'a str, &'a str, &'a [&'a str]);

    fn mk_cards(rows: &[CardRow<'_>]) -> OutputEvidence {
        let card_drafts = rows
            .iter()
            .map(|&(code, title, brief, deps)| StructuredCardDraft {
                code: (!code.is_empty()).then(|| code.into()),
                title: title.into(),
                brief: brief.into(),
                acceptance_criteria: None,
                tags: Vec::new(),
                depends_on_codes: deps.iter().map(|s| (*s).into()).collect(),
                assigned_agent_name: None,
                group_name: None,
                folder_id: None,
                group_id: None,
                size: Some(CardSize::M),
                later: None,
            })
            .collect();
        OutputEvidence {
            card_drafts,
            ..Default::default()
        }
    }

    fn run(c: OutputContract, v: Option<FlowValue>, e: OutputEvidence) -> OutputCheckResult {
        output_check_for(c.kind()).check(&OutputCheckContext {
            contract: c,
            value: v,
            evidence: e,
        })
    }

    #[test]
    fn dispatcher_any_verdict_and_code() {
        for k in [
            OutputKind::Any,
            OutputKind::Text,
            OutputKind::Code,
            OutputKind::Data,
            OutputKind::Verdict,
            OutputKind::Asset,
            OutputKind::Cards,
        ] {
            assert_eq!(output_check_for(k).kind(), k);
        }
        assert!(contract_met(&OutputCheckResult::default()) && !contract_met(&one("e", None)));
        assert!(contract_met(&run(
            OutputContract::Any,
            None,
            OutputEvidence::default()
        )));
        let mis = OutputCheckContext {
            contract: OutputContract::Verdict,
            value: None,
            evidence: OutputEvidence::default(),
        };
        assert!(!contract_met(
            &output_check_for(OutputKind::Any).check(&mis)
        ));

        for (v, ok) in [
            (Some(FlowValue::Text("approve".into())), true),
            (Some(FlowValue::Json(json!(true))), true),
            (Some(FlowValue::Json(json!({"verdict": "reject"}))), true),
            (Some(FlowValue::Text(" ".into())), false),
            (Some(FlowValue::Json(json!({}))), false),
            (Some(FlowValue::Json(json!({"verdict": null}))), false),
            (Some(FlowValue::Skip), false),
            (None, false),
        ] {
            assert_eq!(
                contract_met(&run(OutputContract::Verdict, v, OutputEvidence::default())),
                ok
            );
        }

        let snap = GitSnapshot {
            repo_root: "/r".into(),
            commit_sha: "abc".into(),
            hidden_ref: "refs/x".into(),
            diff_asset: None,
            folder_heads: None,
        };
        let cmd = CheckCommandEvidence {
            command: "cargo test".into(),
            exit_code: Some(1),
            timed_out: true,
            output_tail: "e".into(),
        };
        let ev = OutputEvidence {
            changed_files: vec!["a.rs".into()],
            check_command: Some(cmd),
            ..Default::default()
        };
        for res in [
            run(
                OutputContract::Code {
                    check_command: None,
                },
                None,
                OutputEvidence::default(),
            ),
            run(
                OutputContract::Code {
                    check_command: Some("cargo test".into()),
                },
                Some(FlowValue::Workspace(snap)),
                ev,
            ),
        ] {
            assert!(
                !contract_met(&res)
                    && res.findings.len() == 1
                    && !res.findings[0].message.contains("cargo test")
            );
        }
    }

    #[test]
    fn text_and_asset_tables() {
        let tc = OutputContract::Text {
            expected_files: vec!["docs/spec.md".into()],
        };
        let ul = OutputContract::Text {
            expected_files: Vec::new(),
        };
        let ea = |a| OutputEvidence {
            assets: vec![a],
            ..Default::default()
        };
        let ec = |p: &str| OutputEvidence {
            changed_files: vec![p.into()],
            ..Default::default()
        };
        for (c, v, e, ok) in [
            (
                tc.clone(),
                None,
                ea(mk_asset("docs/spec.md", "text/markdown", 64)),
                true,
            ),
            (
                tc.clone(),
                None,
                ea(mk_asset("docs/spec.md", "text/markdown", 0)),
                false,
            ),
            (tc.clone(), None, ec("docs/spec.md"), false),
            (tc, None, OutputEvidence::default(), false),
            (
                ul.clone(),
                Some(FlowValue::Text("ok".into())),
                OutputEvidence::default(),
                true,
            ),
            (
                ul,
                Some(FlowValue::Text(" ".into())),
                OutputEvidence::default(),
                false,
            ),
        ] {
            assert_eq!(contract_met(&run(c, v, e)), ok);
        }

        let png = mk_asset("hero.png", "image/png", 512);
        let txt = mk_asset("a.txt", "text/plain", 32);
        for (mimes, e, ok) in [
            (vec!["image/png".into()], ea(png.clone()), true),
            (vec!["image/*".into()], ea(png), true),
            (Vec::new(), ea(txt.clone()), true),
            (vec!["image/png".into()], ea(txt), false),
            (vec!["image/png".into()], ec("hero.png"), false),
            (Vec::new(), OutputEvidence::default(), false),
        ] {
            assert_eq!(
                contract_met(&run(
                    OutputContract::Asset {
                        accepted_mimes: mimes
                    },
                    None,
                    e
                )),
                ok
            );
        }
    }

    #[test]
    fn data_and_cards_tables() {
        let specs = [
            ("n", DataFieldType::Number, true),
            ("t", DataFieldType::Text, true),
            ("b", DataFieldType::YesNo, true),
            ("l", DataFieldType::List, true),
            ("o", DataFieldType::Object, true),
            ("dt", DataFieldType::DateTime, true),
            ("opt", DataFieldType::Text, false),
        ];
        let fields: Vec<DataFieldDef> = specs
            .into_iter()
            .map(|(n, field_type, required)| DataFieldDef {
                name: n.into(),
                field_type,
                required,
                description: None,
            })
            .collect();
        let dc = OutputContract::Data {
            json_schema: None,
            fields: Some(fields),
        };
        let with = |k: &str, v: Option<Value>| {
            let mut m = Map::from_iter([
                ("n".into(), json!(1)),
                ("t".into(), json!("a")),
                ("b".into(), json!(true)),
                ("l".into(), json!([1])),
                ("o".into(), json!({})),
                ("dt".into(), json!("2026-11-30T12:00:00Z")),
            ]);
            match v {
                Some(x) => {
                    m.insert(k.into(), x);
                }
                None => {
                    m.remove(k);
                }
            }
            Some(FlowValue::Json(Value::Object(m)))
        };
        for (v, ok) in [
            (with("extra", Some(json!(9))), true),
            (with("dt", Some(json!("2024-02-29T23:59:59.5+02:00"))), true),
            (with("n", None), false),
            (with("n", Some(json!("1"))), false),
            (with("t", Some(json!(2))), false),
            (with("b", Some(json!("yes"))), false),
            (with("l", Some(json!({}))), false),
            (with("o", Some(json!([]))), false),
            (with("dt", Some(json!("2026-02-29T12:00:00Z"))), false),
            (Some(FlowValue::Json(json!(["x"]))), false),
            (None, false),
        ] {
            assert_eq!(
                contract_met(&run(dc.clone(), v, OutputEvidence::default())),
                ok
            );
        }

        let card_cases: &[(&[CardRow<'_>], bool)] = &[
            (&[("C-1", "S", "B", &[]), ("C-2", "A", "B", &["C-1"])], true),
            (&[], false),
            (&[("C-1", " ", "B", &[])], false),
            (&[("C-1", "T", "B", &["C-404"])], false),
            (&[("C-1", "A", "B", &[]), ("C-1", "C", "D", &[])], false),
            (
                &[("C-1", "A", "B", &["C-2"]), ("C-2", "C", "D", &["C-1"])],
                false,
            ),
            (&[("C-1", "A", "B", &["C-1"])], false),
        ];
        for &(rows, ok) in card_cases {
            let res = run(
                OutputContract::Cards {
                    placeholder_note: None,
                },
                None,
                mk_cards(rows),
            );
            assert_eq!(contract_met(&res), ok);
        }
    }

    fn field(name: &str, field_type: DataFieldType, required: bool) -> DataFieldDef {
        DataFieldDef {
            name: name.into(),
            field_type,
            required,
            description: None,
        }
    }

    #[test]
    fn data_field_findings_say_what_is_missing_or_of_the_wrong_type() {
        use DataFieldType::{DateTime, List, Number, Object, Text, YesNo};
        let fields = [
            field("n", Number, true),
            field("t", Text, true),
            field("b", YesNo, true),
            field("l", List, true),
            field("o", Object, true),
            field("dt", DateTime, true),
            field("opt", Number, false),
        ];
        let ok =
            json!({"n": 1, "t": "a", "b": true, "l": [1], "o": {}, "dt": "2026-01-31T09:30:00Z"});
        let with = |key: &str, value: Option<Value>| {
            let mut out = ok.clone();
            if let Value::Object(map) = &mut out {
                match value {
                    Some(value) => map.insert(key.into(), value),
                    None => map.remove(key),
                };
            }
            out
        };
        let all_wrong = json!({"n": "1", "t": 2, "b": "yes", "l": {}, "o": [], "dt": "2026-02-29T12:00:00Z", "opt": "x"});
        let many: Vec<DataFieldDef> = (1..=41)
            .map(|i| field(&format!("f{i}"), Text, true))
            .collect();
        let forty = Value::Object((1..=40).map(|i| (format!("f{i}"), json!("x"))).collect());
        // (fields, value, the sentences)
        let cases: [(&[DataFieldDef], Value, &[&str]); 9] = [
            (&fields, with("extra", Some(json!(9))), &[]),
            (&fields, with("opt", None), &[]),
            (&fields, with("opt", Some(Value::Null)), &[]),
            (
                &fields,
                with("n", None),
                &["Required field 'n' is missing."],
            ),
            (
                &fields,
                with("n", Some(Value::Null)),
                &["Field 'n' must be a number."],
            ),
            (
                &fields,
                all_wrong,
                &[
                    "Field 'n' must be a number.",
                    "Field 't' must be a text string.",
                    "Field 'b' must be a boolean.",
                    "Field 'l' must be a list.",
                    "Field 'o' must be an object.",
                    "Field 'dt' must be a date and time like 2026-01-31T09:30:00Z.",
                    "Field 'opt' must be a number.",
                ],
            ),
            (
                &fields,
                json!(["x"]),
                &["Data output must be a JSON object."],
            ),
            (&[], json!({"any": 1}), &[]),
            // The 41st field is neither in the brief nor checked.
            (&many, forty, &[]),
        ];
        for (fields, value, sentences) in cases {
            let found = data_field_findings(fields, &value);
            let messages: Vec<&str> = found.iter().map(|f| f.message.as_str()).collect();
            assert_eq!(messages, sentences, "{value}");
            // The check of a data contract reports exactly these.
            let contract = OutputContract::Data {
                json_schema: None,
                fields: Some(fields.to_vec()),
            };
            let checked = run(
                contract,
                Some(FlowValue::Json(value)),
                OutputEvidence::default(),
            );
            assert_eq!(checked.findings, found);
        }
    }

    #[test]
    fn a_data_finding_never_holds_the_value() {
        let huge = "x".repeat(10_000);
        // (fields, value): a wrong value of 10,000 characters; a name of 10,000 in a file edited
        // by hand.
        let cases = [
            (
                vec![field("n", DataFieldType::Number, true)],
                json!({ "n": huge }),
            ),
            (
                vec![field(&"n".repeat(10_000), DataFieldType::Text, true)],
                json!({}),
            ),
        ];
        for (fields, value) in cases {
            let errors = data_field_findings(&fields, &value);
            assert_eq!(errors.len(), 1);
            for finding in &errors {
                assert!(finding.message.chars().count() < 100, "{}", finding.message);
                assert!(!finding.message.contains("xx"));
            }
            let record = OutputValidationRecord {
                expected_kind: OutputKind::Data,
                delivered_kind: Some(OutputKind::Data),
                passed: false,
                errors,
                attempt: NonZeroU32::MIN,
            };
            let RepairDecision::Retry { message } = decide_repair(&record) else {
                panic!("a first failure is repaired once");
            };
            assert!(message.chars().count() < 200, "{message}");
        }
    }

    type OwnerCase<'a> = (
        Option<Vec<flow_contracts::AvailableRoutesResponse>>,
        Option<&'a str>,
        &'a [&'a str],
        Option<&'a str>,
        bool,
    );

    #[test]
    fn cards_without_an_owner_route_of_their_folder_are_refused() {
        let route = |tag: &str, name: &str| flow_contracts::RouteTarget {
            tag: Some(tag.into()),
            node_id: NodeId::from(name),
            agent_name: name.into(),
            step_id: None,
        };
        let routes = Some(vec![flow_contracts::AvailableRoutesResponse {
            session_id: flow_contracts::SessionId::new("ses_1"),
            folder_id: Some("web".into()),
            routes: vec![route("ui", "Web Dev")],
            owners_checked: Some(true),
        }]);
        // (owner routes, folder, tags, named owner, passes)
        let cases: [OwnerCase<'_>; 7] = [
            (routes.clone(), Some("web"), &["x", "ui"], None, true),
            (routes.clone(), Some("web"), &["ui"], Some("Web Dev"), true),
            (
                routes.clone(),
                Some("web"),
                &["ui"],
                Some(" web  DEV "),
                true,
            ),
            (routes.clone(), Some("web"), &["api"], None, false),
            (routes.clone(), Some("web"), &["ui"], Some("Docs"), false),
            (routes.clone(), Some("api"), &["ui"], None, false), // GAP-OWNER: other folder
            (None, Some("api"), &[], None, true),
        ];
        for (owner_routes, folder, tags, owner, ok) in cases {
            let mut ev = mk_cards(&[("C-1", "T", "B", &[])]);
            if let Some(draft) = ev.card_drafts.first_mut() {
                draft.folder_id = folder.map(Into::into);
                draft.tags = tags.iter().map(|t| (*t).into()).collect();
                draft.assigned_agent_name = owner.map(Into::into);
            }
            ev.owner_routes = owner_routes;
            let cards = OutputContract::Cards {
                placeholder_note: None,
            };
            assert_eq!(
                contract_met(&run(cards, None, ev)),
                ok,
                "{folder:?} {tags:?}"
            );
        }
        // A named owner that owns no route is to be named again or left out, not tagged.
        let mut ev = mk_cards(&[("C-1", "T", "B", &[])]);
        if let Some(draft) = ev.card_drafts.first_mut() {
            draft.folder_id = Some("web".into());
            draft.tags = vec!["ui".into()];
            draft.assigned_agent_name = Some("QA".into());
        }
        ev.owner_routes = routes;
        let cards = OutputContract::Cards {
            placeholder_note: None,
        };
        let result = run(cards, None, ev);
        let messages: Vec<&str> = (result.findings.iter())
            .map(|f| f.message.as_str())
            .collect();
        assert!(
            messages.contains(
                &"No owner route of the card's folder takes it. Name one of the listed owners \
                  (Web Dev) or leave the name empty."
            ),
            "{messages:?}"
        );
    }

    fn code_ev(
        commits: u32,
        clean: bool,
        exit: Option<i32>,
        owned: Option<&[&str]>,
    ) -> OutputEvidence {
        OutputEvidence {
            changed_files: vec!["src/a.rs".into()],
            git: Some(flow_contracts::GitEvidence {
                commits_after_start: commits,
                tree_clean: clean,
            }),
            check_command: exit.map(|code| CheckCommandEvidence {
                command: "check".into(),
                exit_code: Some(code),
                timed_out: false,
                output_tail: "boom".into(),
            }),
            owned_paths: owned.map(|o| o.iter().map(|s| (*s).into()).collect()),
            ..Default::default()
        }
    }

    #[test]
    fn code_passes_from_git_without_submit_and_enforces_folder_rules() {
        let code = OutputContract::Code {
            check_command: None,
        };
        let one_try = NonZeroU32::MIN;
        for (ev, ok) in [
            (code_ev(1, true, None, None), true),
            (code_ev(1, true, Some(0), Some(&["src/"])), true),
            (code_ev(0, true, None, None), false),
            (code_ev(1, false, None, None), false),
            (code_ev(1, true, Some(2), None), false),
            (code_ev(1, true, None, Some(&["docs", "src/a"])), false),
            (code_ev(1, true, None, Some(&["."])), true),
            (code_ev(1, true, None, Some(&["./", "docs"])), true),
            (code_ev(1, true, None, Some(&[""])), false),
            (code_ev(1, true, None, Some(&["/"])), false),
            (code_ev(1, true, None, Some(&["src", "../x"])), false),
        ] {
            let rec = validate_submission(&code, None, ev, one_try);
            assert_eq!(rec.passed, ok, "{rec:?}");
            assert_eq!(rec.delivered_kind, None);
        }
    }

    #[test]
    fn submission_mismatch_repair_and_consult_answers() {
        let text = OutputContract::Text {
            expected_files: Vec::new(),
        };
        let wrong = SubmittedOutput::Verdict {
            passed: true,
            reason: "ok".into(),
        };
        let first = validate_submission(
            &text,
            Some(&wrong),
            OutputEvidence::default(),
            NonZeroU32::MIN,
        );
        assert!(!first.passed && first.errors.len() == 1);
        let RepairDecision::Retry { message } = decide_repair(&first) else {
            panic!("first failure must be retried");
        };
        assert!(message.contains(&first.errors[0].message));
        let second = OutputValidationRecord {
            attempt: NonZeroU32::MIN.saturating_add(1),
            ..first.clone()
        };
        assert_eq!(
            decide_repair(&second),
            RepairDecision::InvalidOutput {
                errors: first.errors
            }
        );
        let fine = SubmittedOutput::Text { text: "hi".into() };
        let ok = validate_submission(
            &text,
            Some(&fine),
            OutputEvidence::default(),
            NonZeroU32::MIN,
        );
        assert_eq!(decide_repair(&ok), RepairDecision::Accept);
        assert!(contract_met(&check_consult_answer("yes")));
        assert!(!contract_met(&check_consult_answer("  \n")));
    }

    #[test]
    fn each_problem_of_an_asset_look_is_a_finding_with_its_file_and_one_retry() {
        use flow_contracts::{AssetFileProblem, AssetOutputEvidence, FoundAssetFile};
        let contract = |mimes: &[&str]| OutputContract::Asset {
            accepted_mimes: mimes.iter().map(|m| (*m).to_owned()).collect(),
        };
        let look = |files: Vec<FoundAssetFile>, problems| OutputEvidence {
            asset_output: Some(AssetOutputEvidence {
                output_paths: vec!["assets".into()],
                files,
                problems,
            }),
            ..Default::default()
        };
        let outside = AssetFileProblem::OutsideOutputPath {
            path: "x.png".into(),
            output_path: "assets".into(),
        };
        let first = validate_submission(
            &contract(&[]),
            None,
            look(
                Vec::new(),
                vec![outside, AssetFileProblem::TooMany { found: 501 }],
            ),
            NonZeroU32::MIN,
        );
        let errors: Vec<(&str, Option<&str>)> = (first.errors.iter())
            .map(|f| (f.message.as_str(), f.path.as_deref()))
            .collect();
        let sentence = "'x.png' is outside the output path 'assets'. Move it there or remove it.";
        assert_eq!(
            errors,
            [
                (sentence, Some("x.png")),
                (
                    "More than 500 files to hand over. Leave only what is needed.",
                    None
                ),
            ]
        );
        let RepairDecision::Retry { message } = decide_repair(&first) else {
            panic!("a failed look must be retried once");
        };
        assert!(
            message.contains(&format!("{sentence} (x.png)")),
            "{message}"
        );
        let second = OutputValidationRecord {
            attempt: NonZeroU32::MIN.saturating_add(1),
            ..first.clone()
        };
        assert!(matches!(
            decide_repair(&second),
            RepairDecision::InvalidOutput { .. }
        ));

        // No problem: the files the look accepted meet the contract's types.
        let png = FoundAssetFile {
            path: "assets/a.png".into(),
            size_bytes: 10,
            kind: AssetKind::Image,
            mime: "image/png".into(),
            scene_root: None,
            in_lfs: false,
        };
        for (mimes, files, ok) in [
            (&["image/*"][..], vec![png.clone()], true),
            (&["audio/*"][..], vec![png], false),
            (&[][..], Vec::new(), false),
        ] {
            let result = run(contract(mimes), None, look(files, Vec::new()));
            assert_eq!(contract_met(&result), ok, "{mimes:?}");
        }
    }
}
