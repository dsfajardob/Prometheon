//! USAGE-01: a usage record keeps "not reported" apart from 0, and the turn rows kept before
//! FTR-USAGE read and write back unchanged.

use flow_contracts::{ReportedTokens, TokenUsage, TurnAgentExecution, UsageGroupBy, UsageRecord};
use serde_json::json;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn a_turn_row_kept_before_usage_reads_and_writes_back_unchanged() -> TestResult {
    let kept = json!({
        "agent_id": "agt_1", "agent_name": "Builder", "agent_role": "Worker",
        "model_label": "sonnet", "status": "Done", "duration_ms": 1200,
        "tokens": {"input_tokens": 10, "output_tokens": 4}, "cached_tokens": 0,
        "note": null, "consult_targets": [], "incomplete_metrics": false
    });
    let row: TurnAgentExecution = serde_json::from_value(kept.clone())?;
    assert_eq!(row.reported_tokens, None);
    assert_eq!(serde_json::to_value(&row)?, kept);
    Ok(())
}

#[test]
fn a_count_not_reported_is_left_out_and_a_zero_is_kept() -> TestResult {
    let record: UsageRecord = serde_json::from_value(json!({
        "invocation_id": "inv_1", "run_id": "run_1", "node_id": "build", "agent_id": "agt_1",
        "harness_id": "ClaudeCode", "iteration": 1,
        "tokens": {"input_tokens": 0, "cached_tokens": 7},
        "started_at_utc_ms": 1000, "limit_hit": false, "is_demo": false
    }))?;
    let tokens = ReportedTokens {
        input_tokens: Some(0),
        output_tokens: None,
        cached_tokens: Some(7),
    };
    assert_eq!(record.tokens, tokens);
    assert!(!record.tokens.is_complete());
    let written = serde_json::to_value(&record)?;
    assert_eq!(
        written["tokens"],
        json!({"input_tokens": 0, "cached_tokens": 7})
    );
    assert_eq!(serde_json::from_value::<UsageRecord>(written)?, record);
    // The totals counted before FTR-USAGE were both reported.
    let counted = ReportedTokens::from(TokenUsage {
        input_tokens: 3,
        output_tokens: 0,
    });
    assert!(counted.is_complete() && counted.cached_tokens.is_none());
    // One view per group, each named after it.
    let views: Vec<_> = UsageGroupBy::ALL.iter().map(|g| g.view()).collect();
    assert_eq!(views.len(), 7);
    assert!(views.iter().all(|v| v.starts_with("usage_by_")));
    Ok(())
}
