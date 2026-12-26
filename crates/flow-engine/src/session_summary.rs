//! The session summary (FTR-SUMMARY): the facts of what a session did, computed from its stored
//! records, and their Markdown. Pure: the same records give the same summary every time.

use std::collections::BTreeMap;

use flow_contracts::{
    ArtifactRecord, ArtifactType, BoardColumn, CardId, CardReviewEntry, DeliveryRecord,
    DiffFileStat, GateDecision, InvocationRecord, Session, SessionSummaryReport, SummaryAgentUsage,
    SummaryCardLine, SummaryChanges, SummaryDelivery, SummaryDisagreement, SummaryFallback,
    SummaryImage, SummaryObjection, SummaryOutputLine, SummarySendBack,
};

use crate::timeline::wire_name;
use flow_contracts::session_runtime::CardAdvice;

/// The records a summary is computed from.
pub struct SummarySources<'a> {
    pub session: &'a Session,
    pub invocations: &'a [InvocationRecord],
    /// The review advisers' latest verdicts, by card.
    pub advice: &'a BTreeMap<CardId, Vec<CardAdvice>>,
    /// The decisions taken at each card's gate, by card.
    pub reviews: &'a BTreeMap<CardId, Vec<CardReviewEntry>>,
    /// The git diff stats of the session's work.
    pub diff: &'a [DiffFileStat],
    pub deliveries: &'a [DeliveryRecord],
    pub artifacts: &'a [ArtifactRecord],
}

fn card_line(card: &flow_contracts::SessionCard) -> SummaryCardLine {
    SummaryCardLine {
        card_id: card.id.clone(),
        code: card.code.clone(),
        title: card.title.clone(),
        column: card.column,
    }
}

/// The name of the agent behind a run, as the session's turns call it; its id otherwise.
fn agent_names(session: &Session) -> BTreeMap<String, String> {
    session
        .turns
        .iter()
        .flat_map(|turn| turn.agents.iter())
        .filter_map(|exec| {
            exec.agent_id
                .as_ref()
                .map(|id| (id.0.clone(), exec.agent_name.clone()))
        })
        .collect()
}

/// What `sources` say the session did. Every list has a fixed order.
pub fn summarize_session(sources: &SummarySources<'_>) -> SessionSummaryReport {
    let session = sources.session;
    let code_of: BTreeMap<&CardId, &str> = session
        .cards
        .iter()
        .map(|c| (&c.id, c.code.as_str()))
        .collect();
    let names = agent_names(session);
    let name_of = |record: &InvocationRecord| -> String {
        names
            .get(&record.agent_id.0)
            .cloned()
            .unwrap_or_else(|| record.agent_id.0.clone())
    };

    let mut cards: Vec<&flow_contracts::SessionCard> = session.cards.iter().collect();
    cards.sort_by(|a, b| a.code.cmp(&b.code));
    let completed_cards = cards
        .iter()
        .filter(|c| c.column == BoardColumn::Done)
        .map(|c| card_line(c))
        .collect();
    let unfinished = cards
        .iter()
        .filter(|c| c.column != BoardColumn::Done)
        .map(|c| card_line(c))
        .collect();

    let mut turns: Vec<&flow_contracts::SessionTurn> = session.turns.iter().collect();
    turns.sort_by_key(|t| (t.round, t.order_index));
    let outputs = turns
        .iter()
        .flat_map(|turn| {
            turn.outputs.iter().map(|o| SummaryOutputLine {
                turn_title: turn.title.clone(),
                label: o.label.clone(),
                kind: o.kind,
                summary: o.summary.clone(),
            })
        })
        .collect();

    let mut files = sources.diff.to_vec();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let changes = SummaryChanges {
        insertions: files.iter().map(|f| u64::from(f.insertions)).sum(),
        deletions: files.iter().map(|f| u64::from(f.deletions)).sum(),
        files,
    };

    let disagreements = sources
        .advice
        .iter()
        .filter_map(|(card_id, verdicts)| {
            let mut approved_by: Vec<String> = verdicts
                .iter()
                .filter(|v| v.approved)
                .map(|v| v.agent_label.clone())
                .collect();
            let mut objections: Vec<SummaryObjection> = verdicts
                .iter()
                .filter(|v| !v.approved)
                .map(|v| SummaryObjection {
                    agent_label: v.agent_label.clone(),
                    finding: v.finding.clone(),
                })
                .collect();
            if approved_by.is_empty() || objections.is_empty() {
                return None;
            }
            approved_by.sort();
            objections.sort_by(|a, b| a.agent_label.cmp(&b.agent_label));
            Some(SummaryDisagreement {
                card_code: code_of
                    .get(card_id)
                    .map_or_else(|| card_id.0.clone(), |c| (*c).to_owned()),
                approved_by,
                objections,
            })
        })
        .collect::<Vec<_>>();

    let mut send_backs: Vec<SummarySendBack> = sources
        .reviews
        .iter()
        .flat_map(|(card_id, entries)| {
            let code = code_of
                .get(card_id)
                .map_or_else(|| card_id.0.clone(), |c| (*c).to_owned());
            entries
                .iter()
                .filter_map(move |entry| match &entry.decision {
                    GateDecision::SendBack { note } => Some((
                        entry.decided_at_utc_ms,
                        SummarySendBack {
                            card_code: code.clone(),
                            round: entry.round,
                            note: note.clone(),
                        },
                    )),
                    GateDecision::Approve | GateDecision::Select { .. } | GateDecision::Stop => {
                        None
                    }
                })
        })
        .map(|(_, s)| s)
        .collect();
    send_backs
        .sort_by(|a, b| (a.round, &a.card_code, &a.note).cmp(&(b.round, &b.card_code, &b.note)));

    let mut runs: Vec<&InvocationRecord> = sources.invocations.iter().collect();
    runs.sort_by(|a, b| (a.started_at_utc_ms, &a.id).cmp(&(b.started_at_utc_ms, &b.id)));
    let fallbacks = runs
        .iter()
        .filter_map(|r| {
            r.moved.as_ref().map(|m| SummaryFallback {
                agent_name: name_of(r),
                meant_harness_id: m.meant_harness_id.clone(),
                meant_model: m.meant_model.clone(),
                harness_id: m.harness_id.clone(),
                model: m.model.clone(),
                reason: m.reason,
            })
        })
        .collect();
    let mut usage: BTreeMap<String, SummaryAgentUsage> = BTreeMap::new();
    for run in &runs {
        let name = name_of(run);
        let entry = usage
            .entry(name.clone())
            .or_insert_with(|| SummaryAgentUsage {
                agent_name: name,
                runs: 0,
                tokens: 0,
                duration_ms: 0,
                reported_cost_usd: None,
            });
        entry.runs = entry.runs.saturating_add(1);
        entry.tokens = entry
            .tokens
            .saturating_add(run.input_tokens.saturating_add(run.output_tokens));
        entry.duration_ms = entry.duration_ms.saturating_add(run.duration_ms);
        if let Some(cost) = run.cost_usd {
            entry.reported_cost_usd = Some(entry.reported_cost_usd.unwrap_or(0.0) + cost);
        }
    }

    let mut deliveries: Vec<SummaryDelivery> = sources
        .deliveries
        .iter()
        .map(|d| SummaryDelivery {
            target_branch: d.target_branch.clone(),
            folder_id: d.folder_id.clone(),
            delivered_head: d.delivered_head.chars().take(12).collect(),
            delivered_at_utc_ms: d.delivered_at_utc_ms,
            taken_back: d.taken_back.is_some(),
        })
        .collect();
    deliveries.sort_by(|a, b| {
        (a.delivered_at_utc_ms, &a.target_branch).cmp(&(b.delivered_at_utc_ms, &b.target_branch))
    });

    // "What it looks like": the pictures of the last round that made any.
    let round_of: BTreeMap<String, u32> = session
        .turns
        .iter()
        .map(|t| (t.id.0.clone(), t.round))
        .collect();
    let pictures: Vec<&ArtifactRecord> = sources
        .artifacts
        .iter()
        .filter(|a| a.artifact_type == ArtifactType::Image)
        .collect();
    let last_round = pictures
        .iter()
        .filter_map(|a| round_of.get(&a.turn_id.0))
        .max()
        .copied();
    let mut images: Vec<&ArtifactRecord> = pictures
        .into_iter()
        .filter(|a| round_of.get(&a.turn_id.0).copied() == last_round)
        .collect();
    images.sort_by(|a, b| (a.created_at_utc_ms, &a.id).cmp(&(b.created_at_utc_ms, &b.id)));

    SessionSummaryReport {
        session_id: session.id.clone(),
        title: session.title.clone(),
        brief: session.brief.clone(),
        status: session.status,
        completed_cards,
        outputs,
        changes,
        disagreements,
        send_backs,
        fallbacks,
        agents: usage.into_values().collect(),
        unfinished,
        deliveries,
        images: images
            .into_iter()
            .map(|a| SummaryImage {
                artifact_id: a.id.clone(),
                name: a.name.clone(),
                card_id: a.card_id.clone(),
                mime: a.mime.clone(),
                relative_path: Some(a.relative_path.clone()),
            })
            .collect(),
    }
}

/// `text` safe on one Markdown line: control characters and line breaks become spaces and
/// Markdown and HTML marks are escaped.
fn md(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' | '`' | '*' | '_' | '[' | ']' | '#' | '|' | '!' | '~' | '<' | '>' => {
                out.push('\\');
                out.push(ch);
            }
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn section(out: &mut String, title: &str, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    out.push_str("\n## ");
    out.push_str(title);
    out.push_str("\n\n");
    for line in lines {
        out.push_str("- ");
        out.push_str(line);
        out.push('\n');
    }
}

fn card_md(card: &SummaryCardLine) -> String {
    format!(
        "{} {} ({})",
        md(&card.code),
        md(&card.title),
        wire_name(&card.column)
    )
}

/// The summary as Markdown. Every text from records is escaped; the same report gives the same
/// bytes.
pub fn render_summary_markdown(report: &SessionSummaryReport) -> String {
    let mut out = format!(
        "# {}\n\nStatus: {}\n",
        md(&report.title),
        wire_name(&report.status)
    );
    if !report.brief.trim().is_empty() {
        out.push_str("\n> ");
        out.push_str(&md(&report.brief));
        out.push('\n');
    }
    section(
        &mut out,
        "Done",
        &report
            .completed_cards
            .iter()
            .map(card_md)
            .collect::<Vec<_>>(),
    );
    section(
        &mut out,
        "Outputs",
        &report
            .outputs
            .iter()
            .map(|o| {
                format!(
                    "{} · {}: {}",
                    md(&o.turn_title),
                    md(&o.label),
                    md(&o.summary)
                )
            })
            .collect::<Vec<_>>(),
    );
    if !report.changes.files.is_empty() {
        let mut lines = vec![format!(
            "{} files, +{} −{}",
            report.changes.files.len(),
            report.changes.insertions,
            report.changes.deletions
        )];
        lines.extend(report.changes.files.iter().map(|f| {
            format!(
                "`{}` +{} −{}",
                f.path.replace('`', "'"),
                f.insertions,
                f.deletions
            )
        }));
        section(&mut out, "Changes", &lines);
    }
    section(
        &mut out,
        "Where agents disagreed",
        &report
            .disagreements
            .iter()
            .map(|d| {
                let objections = d
                    .objections
                    .iter()
                    .map(|o| match &o.finding {
                        Some(f) => format!("{}: {}", md(&o.agent_label), md(f)),
                        None => md(&o.agent_label),
                    })
                    .collect::<Vec<_>>()
                    .join("; ");
                format!(
                    "{}: approved by {}; not by {}",
                    md(&d.card_code),
                    d.approved_by
                        .iter()
                        .map(|a| md(a))
                        .collect::<Vec<_>>()
                        .join(", "),
                    objections
                )
            })
            .collect::<Vec<_>>(),
    );
    section(
        &mut out,
        "Sent back",
        &report
            .send_backs
            .iter()
            .map(|s| format!("{} in round {}: {}", md(&s.card_code), s.round, md(&s.note)))
            .collect::<Vec<_>>(),
    );
    section(
        &mut out,
        "Moved to another model",
        &report
            .fallbacks
            .iter()
            .map(|f| {
                format!(
                    "{}: {} {} → {} {} ({})",
                    md(&f.agent_name),
                    md(&f.meant_harness_id.0),
                    md(&f.meant_model),
                    md(&f.harness_id.0),
                    md(&f.model),
                    wire_name(&f.reason),
                )
            })
            .collect::<Vec<_>>(),
    );
    section(
        &mut out,
        "Agents",
        &report
            .agents
            .iter()
            .map(|a| {
                let cost = a.reported_cost_usd.map_or_else(
                    || "cost not reported".to_owned(),
                    |c| format!("${c:.2} reported"),
                );
                format!(
                    "{}: {} runs, {} tokens, {} s, {}",
                    md(&a.agent_name),
                    a.runs,
                    a.tokens,
                    a.duration_ms / 1000,
                    cost
                )
            })
            .collect::<Vec<_>>(),
    );
    section(
        &mut out,
        "Not finished",
        &report.unfinished.iter().map(card_md).collect::<Vec<_>>(),
    );
    section(
        &mut out,
        "Delivered",
        &report
            .deliveries
            .iter()
            .map(|d| {
                format!(
                    "{} at {}{}",
                    md(&d.target_branch),
                    md(&d.delivered_head),
                    if d.taken_back { " (taken back)" } else { "" },
                )
            })
            .collect::<Vec<_>>(),
    );
    section(
        &mut out,
        "What it looks like",
        &report
            .images
            .iter()
            .map(|i| md(&i.name))
            .collect::<Vec<_>>(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn with(mut base: Value, extra: Value) -> Value {
        if let (Some(b), Some(more)) = (base.as_object_mut(), extra.as_object()) {
            b.extend(more.clone());
        }
        base
    }

    fn card(id: &str, code: &str, column: &str) -> Value {
        json!({ "id": id, "session_id": "ses_1", "code": code, "title": format!("Title of {code}"), "brief": "", "column": column,
            "tags": [], "depends_on_codes": [], "author_name": "you", "round": 1, "iteration": 1, "max_iterations": 3, "size": "M",
            "commits_count": 0, "passed_qa_first_try": false, "sent_back_count": 0, "total_tokens": 0, "updated_at_utc_ms": 1 })
    }

    fn turn(id: &str, round: u32, extra: Value) -> Value {
        with(
            json!({ "id": id, "session_id": "ses_1", "order_index": round, "round": round, "title": format!("Turn {id}"), "requires": "",
            "output_spec": { "requirement": "Optional", "expected_kind": null, "description": "" }, "human_gate": false, "loop_label": null,
            "status": "Done", "started_at_utc_ms": 1, "ended_at_utc_ms": 2, "duration_ms": 1, "tokens": { "input_tokens": 0, "output_tokens": 0 },
            "agents": [], "outputs": [], "conversation": [], "activity": [] }),
            extra,
        )
    }

    fn agent(id: &str, name: &str) -> Value {
        json!({ "agent_id": id, "agent_name": name, "agent_role": "role", "model_label": "m", "status": "Done", "duration_ms": 0,
            "tokens": { "input_tokens": 0, "output_tokens": 0 }, "cached_tokens": 0, "note": null, "consult_targets": [], "incomplete_metrics": false })
    }

    fn run(id: &str, agent_id: &str, start: i64, extra: Value) -> Value {
        with(
            json!({ "id": id, "run_id": "run1", "node_id": "n1", "agent_id": agent_id, "iteration": 1, "is_demo": false, "succeeded": true,
            "started_at_utc_ms": start, "duration_ms": 2_000, "input_tokens": 10, "output_tokens": 5, "incomplete_metrics": false }),
            extra,
        )
    }

    fn image(id: &str, turn_id: &str, at: i64) -> Value {
        json!({ "id": id, "session_id": "ses_1", "turn_id": turn_id, "producer": "p", "iteration": 1, "name": format!("{id}.png"),
            "relative_path": format!("{id}.png"), "type": "image", "mime": "image/png", "blake3_hash": "0".repeat(64), "size_bytes": 1, "created_at_utc_ms": at })
    }

    struct Fixture {
        session: Session,
        invocations: Vec<InvocationRecord>,
        advice: BTreeMap<CardId, Vec<CardAdvice>>,
        reviews: BTreeMap<CardId, Vec<CardReviewEntry>>,
        diff: Vec<DiffFileStat>,
        deliveries: Vec<DeliveryRecord>,
        artifacts: Vec<ArtifactRecord>,
    }

    fn fixture(title: &str) -> Result<Fixture, serde_json::Error> {
        let agents = json!({ "agents": [agent("agt_a", "Builder"), agent("agt_b", "Checker")],
            "outputs": [{ "id": "o1", "label": "plan", "kind": "Text", "summary": "Three cards", "created_at_utc_ms": 1 }] });
        let session = serde_json::from_value(json!({
            "id": "ses_1", "project_name": "p", "title": title, "brief": "Make the form\ncheck its input", "status": "Completed",
            "yolo_enabled": false, "delivered_round": 0, "current_round": 2, "delivery_policy": "Manual", "commit_author_mode": "KeepAgentName",
            "turns": [turn("trn_1", 1, agents), turn("trn_2", 2, json!({}))],
            "cards": [card("crd_2", "C-2", "InProgress"), card("crd_1", "C-1", "Done"), card("crd_3", "C-3", "Done")],
            "timeline": [], "assets": [], "created_at_utc_ms": 0, "updated_at_utc_ms": 10,
        }))?;
        let advice = |label: &str, approved: bool, finding: Value| {
            json!({ "step_id": "s", "node_id": "n", "agent_label": label, "approved": approved,
            "finding": finding, "stops_yolo": false, "attempt": 1 })
        };
        Ok(Fixture {
            session,
            invocations: serde_json::from_value(json!([
                run("i3", "agt_b", 30, json!({ "cost_usd": 0.25 })),
                run("i1", "agt_a", 10, json!({})),
                run(
                    "i2",
                    "agt_a",
                    20,
                    json!({ "moved": { "attempt": 2, "meant_harness_id": "h1", "meant_model": "m1", "harness_id": "h2", "model": "m2", "reason": "rate_limit" } })
                ),
            ]))?,
            advice: serde_json::from_value(json!({
                "crd_1": [advice("Checker", false, json!("misses the empty case")), advice("Reader", true, Value::Null)],
                "crd_3": [advice("Checker", true, Value::Null)],
            }))?,
            reviews: serde_json::from_value(json!({ "crd_2": [
                { "gate_id": "g1", "round": 1, "decision": { "decision": "send_back", "note": "check on change" }, "by": { "kind": "user" }, "decided_at_utc_ms": 5 },
                { "gate_id": "g1", "round": 1, "decision": { "decision": "approve" }, "by": { "kind": "user" }, "decided_at_utc_ms": 6 },
            ] }))?,
            diff: serde_json::from_value(json!([
                { "path": "src/b.rs", "status": "modified", "insertions": 3, "deletions": 1 },
                { "path": "src/a.rs", "status": "added", "insertions": 10, "deletions": 0 },
            ]))?,
            deliveries: serde_json::from_value(
                json!([{ "delivery_id": "dlv_1", "repo": "/r", "target_branch": "main", "previous_head": "a",
                "delivered_head": "0123456789abcdef", "delivered_at_utc_ms": 9 }]),
            )?,
            artifacts: serde_json::from_value(json!([
                image("old", "trn_1", 1),
                image("new_b", "trn_2", 3),
                image("new_a", "trn_2", 2)
            ]))?,
        })
    }

    fn sources(f: &Fixture) -> SummarySources<'_> {
        SummarySources {
            session: &f.session,
            invocations: &f.invocations,
            advice: &f.advice,
            reviews: &f.reviews,
            diff: &f.diff,
            deliveries: &f.deliveries,
            artifacts: &f.artifacts,
        }
    }

    #[test]
    fn the_same_records_give_the_same_facts_and_markdown() -> Result<(), serde_json::Error> {
        let f = fixture("Form checks")?;
        let report = summarize_session(&sources(&f));
        assert_eq!(report, summarize_session(&sources(&f)));
        assert_eq!(
            render_summary_markdown(&report),
            render_summary_markdown(&summarize_session(&sources(&f)))
        );

        let codes =
            |cards: &[SummaryCardLine]| cards.iter().map(|c| c.code.clone()).collect::<Vec<_>>();
        assert_eq!(codes(&report.completed_cards), ["C-1", "C-3"]);
        assert_eq!(codes(&report.unfinished), ["C-2"]);
        assert_eq!(
            report
                .outputs
                .iter()
                .map(|o| o.label.as_str())
                .collect::<Vec<_>>(),
            ["plan"]
        );
        assert_eq!(
            (
                report.changes.files.first().map(|f| f.path.as_str()),
                report.changes.insertions,
                report.changes.deletions
            ),
            (Some("src/a.rs"), 13, 1)
        );
        assert_eq!(
            report.deliveries.first().map(|d| d.delivered_head.as_str()),
            Some("0123456789ab")
        );
        assert_eq!(
            report
                .images
                .iter()
                .map(|i| i.artifact_id.as_str())
                .collect::<Vec<_>>(),
            ["new_a", "new_b"]
        );
        Ok(())
    }

    #[test]
    fn disagreements_fallbacks_send_backs_and_agent_shares_are_counted()
    -> Result<(), serde_json::Error> {
        let f = fixture("Form checks")?;
        let report = summarize_session(&sources(&f));
        let disagreements: Vec<_> = report
            .disagreements
            .iter()
            .map(|d| {
                (
                    d.card_code.as_str(),
                    d.approved_by.clone(),
                    d.objections
                        .iter()
                        .map(|o| (o.agent_label.as_str(), o.finding.as_deref()))
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        assert_eq!(
            disagreements,
            [(
                "C-1",
                vec!["Reader".to_owned()],
                vec![("Checker", Some("misses the empty case"))]
            )]
        );
        assert_eq!(
            report
                .send_backs
                .iter()
                .map(|s| (s.card_code.as_str(), s.round, s.note.as_str()))
                .collect::<Vec<_>>(),
            [("C-2", 1, "check on change")]
        );
        assert_eq!(
            report
                .fallbacks
                .iter()
                .map(|m| (
                    m.agent_name.as_str(),
                    m.meant_model.as_str(),
                    m.model.as_str()
                ))
                .collect::<Vec<_>>(),
            [("Builder", "m1", "m2")]
        );
        let shares: Vec<_> = report
            .agents
            .iter()
            .map(|a| {
                (
                    a.agent_name.as_str(),
                    a.runs,
                    a.tokens,
                    a.duration_ms,
                    a.reported_cost_usd,
                )
            })
            .collect();
        assert_eq!(
            shares,
            [
                ("Builder", 2, 30, 4_000, None),
                ("Checker", 1, 15, 2_000, Some(0.25))
            ]
        );
        Ok(())
    }

    #[test]
    fn the_markdown_escapes_record_text_and_names_only_recorded_agents()
    -> Result<(), serde_json::Error> {
        let f = fixture("<script>*bold*</script>\n# not a heading")?;
        let markdown = render_summary_markdown(&summarize_session(&sources(&f)));
        assert!(
            markdown.starts_with("# \\<script\\>\\*bold\\*\\</script\\> \\# not a heading\n"),
            "{markdown}"
        );
        assert!(!markdown.contains("<script>"));
        assert!(markdown.contains("> Make the form check its input"));
        for heading in [
            "## Done",
            "## Where agents disagreed",
            "## Sent back",
            "## Moved to another model",
            "## Agents",
            "## Not finished",
            "## Delivered",
            "## What it looks like",
        ] {
            assert!(markdown.contains(heading), "{heading}");
        }
        assert!(markdown.contains("- Checker: 1 runs, 15 tokens, 2 s, $0.25 reported"));
        Ok(())
    }
}
