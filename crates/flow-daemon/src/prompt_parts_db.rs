//! The tokens each source put into an invocation's prompts, one row per part (EPC-021
//! FTR-SEEN). The texts stay in the invocation row; a row holds labels and counts only.

use flow_contracts::{RecordedPromptPart, session_runtime::InvocationPlan};
use flow_engine::mask_secrets;
use serde::{Serialize, de::DeserializeOwned};
use sqlx::{Row, sqlite::SqliteRow};

use crate::{WorkspaceDb, error::DaemonError};

/// One invocation's measured parts and what they are stored with.
pub struct PromptPartsWrite<'a> {
    pub plan: &'a InvocationPlan,
    /// The model asked for; `None` is the CLI's default.
    pub model: Option<&'a str>,
    /// The tokenizer that counted, when one did.
    pub tokenizer: Option<&'a str>,
    /// In the order of the plan's system parts, then its main parts.
    pub parts: &'a [RecordedPromptPart],
    pub now_utc_ms: i64,
}

/// Which runs' parts a summary sums. Demo runs never count.
#[derive(Clone, Debug, Default)]
pub struct PromptPartsFilter {
    pub agent_id: Option<String>,
    pub session_id: Option<String>,
    pub since_utc_ms: Option<i64>,
}

/// One stored invocation's parts with the tokenizer that counted them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredPromptParts {
    pub invocation_id: String,
    pub parts: Vec<RecordedPromptPart>,
    pub tokenizer: Option<String>,
}

fn word<T: Serialize>(value: &T) -> Result<String, DaemonError> {
    let value = serde_json::to_value(value)?;
    Ok(value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned))
}

fn unword<T: DeserializeOwned>(name: String) -> Result<T, DaemonError> {
    Ok(serde_json::from_value(serde_json::Value::String(name))?)
}

fn int(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

fn part_of(row: &SqliteRow) -> Result<RecordedPromptPart, DaemonError> {
    let tokens: i64 = row.try_get("token_count")?;
    Ok(RecordedPromptPart {
        section: unword(row.try_get("section")?)?,
        origin: unword(row.try_get("origin")?)?,
        category: unword(row.try_get("source")?)?,
        item: row.try_get("origin_item")?,
        tokens: u64::try_from(tokens).unwrap_or(0),
        method: unword(row.try_get("count_method")?)?,
    })
}

const COLUMNS: &str = "p.invocation_id, p.section, p.origin, p.source, p.origin_item,
    p.token_count, p.count_method, p.tokenizer_id";

impl WorkspaceDb {
    /// Replaces the prompt part rows of the plan's invocation (a retry writes them again). A
    /// label is masked before it is stored; no text of a part is.
    pub async fn record_prompt_parts(&self, w: &PromptPartsWrite<'_>) -> Result<(), DaemonError> {
        let plan = w.plan;
        let chars = (plan.prompt.system_parts.iter())
            .chain(&plan.prompt.main_parts)
            .map(|p| p.content.chars().count());
        let mut tx = self.pool().begin().await?;
        sqlx::query("DELETE FROM prompt_parts WHERE invocation_id = ?1")
            .bind(&plan.invocation_id)
            .execute(&mut *tx)
            .await?;
        for (ordinal, (part, chars)) in w.parts.iter().zip(chars).enumerate() {
            sqlx::query(
                "INSERT INTO prompt_parts (invocation_id, ordinal, run_id, node_id, session_id,
                    project_id, agent_id, model, section, source, origin, origin_item,
                    token_count, count_method, tokenizer_id, char_count, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5,
                    (SELECT json_extract(session_json, '$.project_id') FROM sessions WHERE id = ?5),
                    ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            )
            .bind(&plan.invocation_id)
            .bind(i64::try_from(ordinal).unwrap_or(i64::MAX))
            .bind(plan.run_id.as_str())
            .bind(plan.node_id.as_str())
            .bind(plan.session_id.as_ref().map(|s| s.as_str()))
            .bind(plan.agent_id.as_str())
            .bind(w.model)
            .bind(word(&part.section)?)
            .bind(word(&part.category)?)
            .bind(word(&part.origin)?)
            .bind(part.item.as_deref().map(mask_secrets))
            .bind(int(part.tokens))
            .bind(word(&part.method)?)
            .bind(w.tokenizer)
            .bind(int(u64::try_from(chars).unwrap_or(u64::MAX)))
            .bind(w.now_utc_ms)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// The stored parts of each invocation `key` names: one invocation, or a run's (narrowed to
    /// one node), in the order they ran. An invocation with no rows is left out.
    pub async fn prompt_parts_of(
        &self,
        run: bool,
        key: &str,
        node_id: Option<&str>,
    ) -> Result<Vec<StoredPromptParts>, DaemonError> {
        let sql = format!(
            "SELECT {COLUMNS} FROM prompt_parts p
             WHERE {} AND (?2 IS NULL OR p.node_id = ?2)
             ORDER BY p.created_at_ms, p.invocation_id, p.ordinal",
            if run {
                "p.run_id = ?1"
            } else {
                "p.invocation_id = ?1"
            }
        );
        let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(key)
            .bind(node_id)
            .fetch_all(self.pool())
            .await?;
        let mut out: Vec<StoredPromptParts> = Vec::new();
        for row in &rows {
            let id: String = row.try_get("invocation_id")?;
            let part = part_of(row)?;
            match out.last_mut().filter(|s| s.invocation_id == id) {
                Some(stored) => stored.parts.push(part),
                None => out.push(StoredPromptParts {
                    invocation_id: id,
                    parts: vec![part],
                    tokenizer: row.try_get("tokenizer_id")?,
                }),
            }
        }
        Ok(out)
    }

    /// The parts of the runs `filter` keeps, demo runs left out, with how many invocations they
    /// came from.
    pub async fn prompt_parts_summed(
        &self,
        filter: &PromptPartsFilter,
    ) -> Result<(Vec<RecordedPromptPart>, u32), DaemonError> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM prompt_parts p
             LEFT JOIN invocations i ON i.id = p.invocation_id
             WHERE COALESCE(i.is_demo, 0) = 0
               AND (?1 IS NULL OR p.agent_id = ?1) AND (?2 IS NULL OR p.session_id = ?2)
               AND (?3 IS NULL OR p.created_at_ms >= ?3)
             ORDER BY p.invocation_id, p.ordinal"
        )))
        .bind(filter.agent_id.as_deref())
        .bind(filter.session_id.as_deref())
        .bind(filter.since_utc_ms)
        .fetch_all(self.pool())
        .await?;
        let mut ids = std::collections::BTreeSet::new();
        let mut parts = Vec::with_capacity(rows.len());
        for row in &rows {
            ids.insert(row.try_get::<String, _>("invocation_id")?);
            parts.push(part_of(row)?);
        }
        Ok((parts, u32::try_from(ids.len()).unwrap_or(u32::MAX)))
    }
}
