#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Invocation records in the workspace store (`<workspace>/.prometheon/store.db`, HC8): one row
//! per invocation with its trace, and its tokens per model in `invocation_usage`.

use flow_contracts::{
    HarnessId, TokenUsage,
    session_runtime::{InvocationPlan, InvocationResult},
};
use serde::Serialize;

use crate::{WorkspaceDb, error::DaemonError};

/// The snake_case wire name of a unit enum value (`work`, `invalid_output`).
fn wire_name(value: &impl Serialize) -> Option<String> {
    serde_json::to_value(value)
        .ok()?
        .as_str()
        .map(str::to_owned)
}

fn json(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned())
}

fn int(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

impl WorkspaceDb {
    /// How many consults the invocation `parent_invocation_id` has already made.
    pub async fn count_consults(&self, parent_invocation_id: &str) -> Result<u32, DaemonError> {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM invocations WHERE parent_invocation_id = ?1 AND kind = 'consult'",
        )
        .bind(parent_invocation_id)
        .fetch_one(self.pool())
        .await?;
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    /// Stores how an invocation ran and ended, replacing an earlier record of the same id, with
    /// one `invocation_usage` row per model.
    pub async fn record_invocation(
        &self,
        plan: &InvocationPlan,
        result: &InvocationResult,
    ) -> Result<(), DaemonError> {
        let (zero, usages) = (TokenUsage::default(), result.usage.iter().map(|u| u.usage));
        let total = usages.fold(zero, |sum, u| sum.saturating_add(&u));
        let costs = result.usage.iter().filter_map(|u| u.cost_usd);
        let cost = costs.reduce(|a, b| a + b);
        let mut tx = self.pool().begin().await?;
        sqlx::query(
            "INSERT OR REPLACE INTO invocations (id, run_id, node_id, agent_id, iteration, is_demo,
                succeeded, started_at_utc_ms, duration_ms, input_tokens, output_tokens, cost_usd,
                incomplete_metrics, reasoning_text, kind, session_id, turn_id, card_id,
                parent_invocation_id, conversation_id, agent_snapshot_json, prompt_parts_json,
                first_output_at_utc_ms, cli_session_id, start_ref, output_validation_json,
                error_class, error_message, meant_harness_id, meant_model, moved_reason,
                cut_patch_artifact_id, stuck_json)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32)",
        )
        .bind(&plan.invocation_id)
        .bind(plan.run_id.as_str())
        .bind(plan.node_id.as_str())
        .bind(plan.agent_id.as_str())
        .bind(i64::from(plan.iteration))
        .bind(i64::from(result.error_class.is_none()))
        .bind(result.started_at_utc_ms)
        .bind(int(result.duration_ms))
        .bind(int(total.input_tokens))
        .bind(int(total.output_tokens))
        .bind(cost)
        .bind(i64::from(result.usage_incomplete.unwrap_or(false)))
        .bind(result.reasoning_text.as_deref())
        .bind(wire_name(&plan.kind))
        .bind(plan.session_id.as_ref().map(|s| s.0.as_str()))
        .bind(plan.turn_id.as_ref().map(|t| t.0.as_str()))
        .bind(plan.card_id.as_ref().map(|c| c.0.as_str()))
        .bind(plan.parent_invocation_id.as_deref())
        .bind(plan.conversation_id.as_deref())
        .bind(json(&plan.agent_snapshot))
        .bind(json(&plan.prompt))
        .bind(result.first_output_at_utc_ms)
        .bind(result.cli_session_id.as_deref())
        .bind(plan.start_ref.as_deref())
        .bind(json(&result.output_validation))
        .bind(result.error_class.as_ref().and_then(wire_name))
        .bind(result.error_message.as_deref())
        .bind(result.meant_harness_id.as_ref().map(HarnessId::as_str))
        .bind(result.meant_model.as_deref())
        .bind(result.moved_reason.as_ref().and_then(wire_name))
        .bind(result.cut_patch_artifact_id.as_deref())
        .bind(result.stuck.as_ref().map(json))
        .execute(&mut *tx)
        .await?;
        for u in &result.usage {
            sqlx::query(
                "INSERT OR REPLACE INTO invocation_usage (invocation_id, model, input_tokens, output_tokens,
                    cached_input_tokens, cache_write_tokens, reasoning_tokens, cost_usd)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )
            .bind(&plan.invocation_id)
            .bind(&u.model)
            .bind(int(u.usage.input_tokens))
            .bind(int(u.usage.output_tokens))
            .bind(int(u.cached_input_tokens))
            .bind(int(u.cache_write_tokens))
            .bind(int(u.reasoning_tokens))
            .bind(u.cost_usd)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}
