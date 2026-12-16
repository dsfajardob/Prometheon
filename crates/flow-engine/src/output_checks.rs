//! Pure output contract checks (`OutputCheck`), one zero-sized checker per `OutputKind`.
//!
//! No filesystem, process, or clock access: every check judges only [`OutputCheckContext`].
//! Evidence the context does not carry is reported as a finding, never assumed.

use std::collections::BTreeMap;

use flow_contracts::projects_agents::{DataFieldDef, DataFieldType};
use flow_contracts::{
    AssetHandle, FindingSeverity, FlowValue, OutputCheck, OutputCheckContext, OutputCheckResult,
    OutputContract, OutputFinding, OutputKind, StructuredCardDraft,
};
use serde_json::Value;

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

fn err(message: impl Into<String>, path: Option<String>) -> OutputFinding {
    OutputFinding {
        severity: FindingSeverity::Error,
        message: message.into(),
        path,
    }
}

fn one(message: impl Into<String>, path: Option<String>) -> OutputCheckResult {
    OutputCheckResult {
        findings: vec![err(message, path)],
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
    if let Some(FlowValue::Asset(handle)) = &ctx.value {
        out.push(handle);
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
            return match &ctx.value {
                Some(FlowValue::Text(s)) if !s.trim().is_empty() => OutputCheckResult::default(),
                Some(FlowValue::Text(_)) => one("Submitted text output is empty.", None),
                Some(FlowValue::Asset(a)) if a.size_bytes > 0 => OutputCheckResult::default(),
                Some(FlowValue::Asset(a)) => {
                    one("Submitted text file is empty.", Some(a.filename.clone()))
                }
                None | Some(FlowValue::Json(_) | FlowValue::Workspace(_) | FlowValue::Skip) => {
                    if assets.iter().any(|a| a.size_bytes > 0) {
                        OutputCheckResult::default()
                    } else if let Some(a) = assets.first() {
                        one("Produced text file is empty.", Some(a.filename.clone()))
                    } else if !ctx.evidence.changed_files.is_empty() {
                        one(
                            "Changed files lack size evidence to verify non-empty text.",
                            None,
                        )
                    } else {
                        one("No non-empty text output or file was provided.", None)
                    }
                }
            };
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
                findings.push(err(
                    "Expected text file is missing from output evidence.",
                    path,
                ));
            }
        }
        OutputCheckResult { findings }
    }
}

impl OutputCheck for CodeOutputCheck {
    fn kind(&self) -> OutputKind {
        OutputKind::Code
    }

    fn check(&self, ctx: &OutputCheckContext) -> OutputCheckResult {
        let OutputContract::Code { check_command: _ } = &ctx.contract else {
            return mismatch(OutputKind::Code, ctx.contract.kind());
        };
        // Legacy `check_command` in contract and evidence is ignored. `OutputCheckContext` lacks
        // commit-after-start-ref and clean-tree evidence, so report the missing evidence once.
        one(
            "Missing commit history after start ref and clean-tree evidence.",
            None,
        )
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
        let map = match &ctx.value {
            None => return one("No data value was provided in the output context.", None),
            Some(FlowValue::Json(Value::Object(m))) => m,
            Some(
                FlowValue::Json(
                    Value::Null
                    | Value::Bool(_)
                    | Value::Number(_)
                    | Value::String(_)
                    | Value::Array(_),
                )
                | FlowValue::Text(_)
                | FlowValue::Asset(_)
                | FlowValue::Workspace(_)
                | FlowValue::Skip,
            ) => return one("Data output must be a JSON object.", None),
        };
        let mut findings = Vec::new();
        for field in fields.iter().flatten() {
            check_data_field(map, field, &mut findings);
        }
        OutputCheckResult { findings }
    }
}

fn check_data_field(
    map: &serde_json::Map<String, Value>,
    f: &DataFieldDef,
    out: &mut Vec<OutputFinding>,
) {
    let path = Some(f.name.clone());
    match map.get(&f.name) {
        None if f.required => out.push(err(
            format!("Required field '{}' is missing.", f.name),
            path,
        )),
        None => {}
        Some(v) => {
            let (ok, label) = match f.field_type {
                DataFieldType::Number => (v.is_number(), "a number"),
                DataFieldType::Text => (v.is_string(), "a text string"),
                DataFieldType::YesNo => (v.is_boolean(), "a boolean"),
                DataFieldType::List => (v.is_array(), "a list"),
                DataFieldType::Object => (v.is_object(), "an object"),
                DataFieldType::DateTime => {
                    (v.as_str().is_some_and(is_rfc3339), "an RFC 3339 date-time")
                }
            };
            if !ok {
                out.push(err(format!("Field '{}' must be {label}.", f.name), path));
            }
        }
    }
}

fn digits(bytes: &[u8]) -> Option<u32> {
    (!bytes.is_empty())
        .then_some(bytes)?
        .iter()
        .try_fold(0u32, |acc, &b| {
            b.is_ascii_digit()
                .then(|| acc.checked_mul(10)?.checked_add(u32::from(b - b'0')))?
        })
}

fn is_rfc3339(s: &str) -> bool {
    let b = s.as_bytes();
    if !s.is_ascii()
        || b.len() < 20
        || b.get(4) != Some(&b'-')
        || b.get(7) != Some(&b'-')
        || !matches!(b.get(10), Some(&b'T' | &b't'))
        || b.get(13) != Some(&b':')
        || b.get(16) != Some(&b':')
    {
        return false;
    }
    let (Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(se)) = (
        b.get(0..4).and_then(digits),
        b.get(5..7).and_then(digits),
        b.get(8..10).and_then(digits),
        b.get(11..13).and_then(digits),
        b.get(14..16).and_then(digits),
        b.get(17..19).and_then(digits),
    ) else {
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
        match &ctx.value {
            None => one("No verdict value was provided in the output context.", None),
            Some(FlowValue::Skip) => one("Output was skipped instead of a verdict.", None),
            Some(FlowValue::Text(s)) if !s.trim().is_empty() => OutputCheckResult::default(),
            Some(FlowValue::Text(_)) => one("Verdict text value is empty.", None),
            Some(FlowValue::Json(Value::Bool(_))) => OutputCheckResult::default(),
            Some(FlowValue::Json(Value::String(s))) if !s.trim().is_empty() => {
                OutputCheckResult::default()
            }
            Some(FlowValue::Json(Value::String(_))) => one("Verdict string value is empty.", None),
            Some(FlowValue::Json(Value::Object(m))) if m.is_empty() => {
                one("Verdict JSON object is empty.", None)
            }
            Some(FlowValue::Json(Value::Object(m))) => match m.get("verdict") {
                Some(Value::Null) => one("Verdict field must not be null.", Some("verdict".into())),
                Some(Value::String(s)) if s.trim().is_empty() => {
                    one("Verdict field must not be empty.", Some("verdict".into()))
                }
                None
                | Some(
                    Value::String(_)
                    | Value::Bool(_)
                    | Value::Number(_)
                    | Value::Array(_)
                    | Value::Object(_),
                ) => OutputCheckResult::default(),
            },
            Some(FlowValue::Json(Value::Null | Value::Number(_) | Value::Array(_))) => one(
                "Verdict must be a non-empty text, boolean, or JSON object.",
                None,
            ),
            Some(FlowValue::Asset(_) | FlowValue::Workspace(_)) => {
                one("Verdict output must be a text or JSON verdict value.", None)
            }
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
        let assets = assets_in(ctx);
        if assets.is_empty() {
            return if !ctx.evidence.changed_files.is_empty() {
                one(
                    "Changed files lack MIME metadata to verify asset contract.",
                    None,
                )
            } else {
                one(
                    "No produced asset files were provided in output evidence.",
                    None,
                )
            };
        }
        if accepted_mimes.is_empty()
            || assets
                .iter()
                .any(|a| accepted_mimes.iter().any(|m| mime_ok(&a.mime, m)))
        {
            OutputCheckResult::default()
        } else {
            one(
                format!(
                    "No produced asset matches accepted MIME ({}).",
                    accepted_mimes.join(", ")
                ),
                None,
            )
        }
    }
}

fn mime_ok(actual: &str, accepted: &str) -> bool {
    let base = |s: &str| s.split(';').next().unwrap_or(s).trim().to_ascii_lowercase();
    let (a, b) = (base(actual), base(accepted));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if b == "*/*" {
        return true;
    }
    if let Some(prefix) = b.strip_suffix("/*") {
        return a
            .strip_prefix(prefix)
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
        let (labels, ids) = check_cards(cards, &mut findings);
        let mut deps = vec![Vec::new(); cards.len()];
        for (i, card) in cards.iter().enumerate() {
            let lbl = labels.get(i).cloned().unwrap_or_default();
            for dep in &card.depends_on_codes {
                let code = dep.trim();
                if code.is_empty() {
                    findings.push(err(
                        "Card dependency code must not be empty.",
                        Some(lbl.clone()),
                    ));
                } else if let Some(&dst) = ids.get(code) {
                    if let Some(adj) = deps.get_mut(i) {
                        adj.push(dst);
                    }
                } else {
                    findings.push(err(
                        format!("Card depends on unknown card '{code}'."),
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

fn check_cards(
    cards: &[StructuredCardDraft],
    out: &mut Vec<OutputFinding>,
) -> (Vec<String>, BTreeMap<String, usize>) {
    let (mut labels, mut ids) = (Vec::with_capacity(cards.len()), BTreeMap::new());
    for (i, c) in cards.iter().enumerate() {
        let fallback = format!("cards[{i}]");
        let lbl = match &c.code {
            Some(raw) if raw.trim().is_empty() => {
                out.push(err(
                    "Card code must not be empty when provided.",
                    Some(fallback.clone()),
                ));
                fallback
            }
            Some(raw) => {
                let code = raw.trim().to_owned();
                if ids.insert(code.clone(), i).is_some() {
                    out.push(err(
                        "Duplicate card code in card output.",
                        Some(code.clone()),
                    ));
                }
                code
            }
            None => fallback,
        };
        if c.title.trim().is_empty() {
            out.push(err("Card title must not be empty.", Some(lbl.clone())));
        }
        if c.brief.trim().is_empty() {
            out.push(err("Card brief must not be empty.", Some(lbl.clone())));
        }
        labels.push(lbl);
    }
    (labels, ids)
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
                            format!("Card dependency cycle: {}.", chain.join(" -> ")),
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
    use flow_contracts::{
        AssetKind, Blake3Hash, CardSize, CheckCommandEvidence, GitSnapshot, NodeId, OutputEvidence,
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
            producer_node: NodeId::from("agent_1"),
        }
    }

    fn mk_card(code: Option<&str>, title: &str, brief: &str, deps: &[&str]) -> StructuredCardDraft {
        StructuredCardDraft {
            code: code.map(str::to_owned),
            title: title.into(),
            brief: brief.into(),
            acceptance_criteria: None,
            tags: Vec::new(),
            depends_on_codes: deps.iter().map(|s| (*s).to_owned()).collect(),
            assigned_agent_name: None,
            group_name: None,
            size: CardSize::M,
        }
    }

    fn run(
        contract: OutputContract,
        value: Option<FlowValue>,
        evidence: OutputEvidence,
    ) -> OutputCheckResult {
        let kind = contract.kind();
        output_check_for(kind).check(&OutputCheckContext {
            contract,
            value,
            evidence,
        })
    }

    fn ev_assets(assets: Vec<AssetHandle>) -> OutputEvidence {
        OutputEvidence {
            assets,
            ..Default::default()
        }
    }

    fn ev_changed(changed_files: Vec<String>) -> OutputEvidence {
        OutputEvidence {
            changed_files,
            ..Default::default()
        }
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
        assert!(contract_met(&OutputCheckResult::default()));
        assert!(!contract_met(&one("err", None)));
        assert!(contract_met(&run(
            OutputContract::Any,
            None,
            OutputEvidence::default()
        )));
        let mis = output_check_for(OutputKind::Any).check(&OutputCheckContext {
            contract: OutputContract::Verdict,
            value: None,
            evidence: OutputEvidence::default(),
        });
        assert!(!contract_met(&mis));

        for (name, val, ok) in [
            ("text", Some(FlowValue::Text("approve".into())), true),
            ("bool", Some(FlowValue::Json(json!(true))), true),
            (
                "obj",
                Some(FlowValue::Json(json!({"verdict": "reject"}))),
                true,
            ),
            ("blank", Some(FlowValue::Text(" ".into())), false),
            ("empty obj", Some(FlowValue::Json(json!({}))), false),
            ("skip", Some(FlowValue::Skip), false),
            ("none", None, false),
        ] {
            assert_eq!(
                contract_met(&run(
                    OutputContract::Verdict,
                    val,
                    OutputEvidence::default()
                )),
                ok,
                "{name}"
            );
        }

        let snap = GitSnapshot {
            repo_root: "/tmp/r".into(),
            commit_sha: "abc".into(),
            hidden_ref: "refs/x".into(),
            diff_asset: None,
        };
        let cmd = CheckCommandEvidence {
            command: "cargo test".into(),
            exit_code: Some(1),
            timed_out: true,
            output_tail: "e".into(),
        };
        let code_ev = OutputEvidence {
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
                code_ev,
            ),
        ] {
            assert!(!contract_met(&res) && res.findings.len() == 1);
            assert!(!res.findings[0].message.contains("cargo test"));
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
        for (name, c, v, ev, ok) in [
            (
                "present",
                tc.clone(),
                None,
                ev_assets(vec![mk_asset("docs/spec.md", "text/markdown", 64)]),
                true,
            ),
            (
                "empty",
                tc.clone(),
                None,
                ev_assets(vec![mk_asset("docs/spec.md", "text/markdown", 0)]),
                false,
            ),
            (
                "no size",
                tc.clone(),
                None,
                ev_changed(vec!["docs/spec.md".into()]),
                false,
            ),
            ("missing", tc, None, OutputEvidence::default(), false),
            (
                "inline",
                ul.clone(),
                Some(FlowValue::Text("ok".into())),
                OutputEvidence::default(),
                true,
            ),
            (
                "blank",
                ul,
                Some(FlowValue::Text(" ".into())),
                OutputEvidence::default(),
                false,
            ),
        ] {
            assert_eq!(contract_met(&run(c, v, ev)), ok, "{name}");
        }
        let png = mk_asset("hero.png", "image/png", 512);
        let txt = mk_asset("a.txt", "text/plain", 32);
        for (name, mimes, ev, ok) in [
            (
                "exact",
                vec!["image/png".into()],
                ev_assets(vec![png.clone()]),
                true,
            ),
            (
                "wildcard",
                vec!["image/*".into()],
                ev_assets(vec![png]),
                true,
            ),
            ("any", Vec::new(), ev_assets(vec![txt.clone()]), true),
            (
                "wrong",
                vec!["image/png".into()],
                ev_assets(vec![txt]),
                false,
            ),
            (
                "no mime",
                vec!["image/png".into()],
                ev_changed(vec!["hero.png".into()]),
                false,
            ),
            ("none", Vec::new(), OutputEvidence::default(), false),
        ] {
            assert_eq!(
                contract_met(&run(
                    OutputContract::Asset {
                        accepted_mimes: mimes
                    },
                    None,
                    ev
                )),
                ok,
                "{name}"
            );
        }
    }

    #[test]
    fn data_table_all_types() {
        let fd = |n: &str, t: DataFieldType, r: bool| DataFieldDef {
            name: n.into(),
            field_type: t,
            required: r,
            description: None,
        };
        let c = OutputContract::Data {
            json_schema: None,
            fields: Some(vec![
                fd("n", DataFieldType::Number, true),
                fd("t", DataFieldType::Text, true),
                fd("b", DataFieldType::YesNo, true),
                fd("l", DataFieldType::List, true),
                fd("o", DataFieldType::Object, true),
                fd("dt", DataFieldType::DateTime, true),
                fd("opt", DataFieldType::Text, false),
            ]),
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
                Some(val) => {
                    m.insert(k.into(), val);
                }
                None => {
                    m.remove(k);
                }
            }
            Some(FlowValue::Json(Value::Object(m)))
        };
        for (name, val, ok) in [
            ("valid+extra", with("extra", Some(json!(9))), true),
            (
                "leap+offset",
                with("dt", Some(json!("2024-02-29T23:59:59.5+02:00"))),
                true,
            ),
            ("missing req", with("n", None), false),
            ("bad num", with("n", Some(json!("1"))), false),
            ("bad text", with("t", Some(json!(2))), false),
            ("bad bool", with("b", Some(json!("yes"))), false),
            ("bad list", with("l", Some(json!({}))), false),
            ("bad obj", with("o", Some(json!([]))), false),
            (
                "bad dt",
                with("dt", Some(json!("2026-02-29T12:00:00Z"))),
                false,
            ),
            ("non-obj", Some(FlowValue::Json(json!(["x"]))), false),
            ("none", None, false),
        ] {
            assert_eq!(
                contract_met(&run(c.clone(), val, OutputEvidence::default())),
                ok,
                "{name}"
            );
        }
    }

    #[test]
    fn cards_table() {
        for (name, card_drafts, ok) in [
            (
                "dag",
                vec![
                    mk_card(Some("C-1"), "S", "B", &[]),
                    mk_card(Some("C-2"), "A", "B", &["C-1"]),
                ],
                true,
            ),
            ("empty", Vec::new(), false),
            (
                "blank title",
                vec![mk_card(Some("C-1"), " ", "B", &[])],
                false,
            ),
            (
                "unknown dep",
                vec![mk_card(Some("C-1"), "T", "B", &["C-404"])],
                false,
            ),
            (
                "dup code",
                vec![
                    mk_card(Some("C-1"), "A", "B", &[]),
                    mk_card(Some("C-1"), "C", "D", &[]),
                ],
                false,
            ),
            (
                "2-cycle",
                vec![
                    mk_card(Some("C-1"), "A", "B", &["C-2"]),
                    mk_card(Some("C-2"), "C", "D", &["C-1"]),
                ],
                false,
            ),
            (
                "self-cycle",
                vec![mk_card(Some("C-1"), "A", "B", &["C-1"])],
                false,
            ),
        ] {
            let ev = OutputEvidence {
                card_drafts,
                ..Default::default()
            };
            assert_eq!(
                contract_met(&run(
                    OutputContract::Cards {
                        placeholder_note: None
                    },
                    None,
                    ev
                )),
                ok,
                "{name}"
            );
        }
    }
}
