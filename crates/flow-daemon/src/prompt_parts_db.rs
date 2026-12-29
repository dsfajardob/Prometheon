//! The tokens each source put into an invocation's prompts, one row per part (EPC-021
//! FTR-SEEN). The texts stay in the invocation row; a row holds labels and counts only.

use flow_contracts::{PromptSourceShare, RecordedPromptPart, session_runtime::InvocationPlan};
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

/// Which prompt-part rows [`WorkspaceDb::prompt_parts_of`] selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptPartsTarget<'a> {
    /// One invocation's recorded prompt parts.
    Invocation(&'a str),
    /// Every recorded invocation of a run, optionally narrowed to a single `node_id`.
    Run {
        run_id: &'a str,
        node_id: Option<&'a str>,
    },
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
            .bind(
                plan.session_id
                    .as_ref()
                    .map(flow_contracts::SessionId::as_str),
            )
            .bind(plan.agent_id.as_str())
            .bind(w.model.map(mask_secrets))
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

    /// The stored parts of each invocation selected by `target`: one invocation, or a run's
    /// invocations (optionally narrowed to one node), in the order they ran. An invocation with
    /// no rows is left out.
    pub async fn prompt_parts_of(
        &self,
        target: PromptPartsTarget<'_>,
    ) -> Result<Vec<StoredPromptParts>, DaemonError> {
        let rows = match target {
            PromptPartsTarget::Invocation(id) => {
                let sql = format!(
                    "SELECT {COLUMNS} FROM prompt_parts p
                     WHERE p.invocation_id = ?1
                     ORDER BY p.created_at_ms, p.invocation_id, p.ordinal"
                );
                sqlx::query(sqlx::AssertSqlSafe(sql))
                    .bind(id)
                    .fetch_all(self.pool())
                    .await?
            }
            PromptPartsTarget::Run { run_id, node_id } => {
                let sql = format!(
                    "SELECT {COLUMNS} FROM prompt_parts p
                     WHERE p.run_id = ?1 AND (?2 IS NULL OR p.node_id = ?2)
                     ORDER BY p.created_at_ms, p.invocation_id, p.ordinal"
                );
                sqlx::query(sqlx::AssertSqlSafe(sql))
                    .bind(run_id)
                    .bind(node_id)
                    .fetch_all(self.pool())
                    .await?
            }
        };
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

    /// The parts of the runs `filter` keeps, demo runs left out, summed in the store by source
    /// and item (percent left 0), with how many invocations they came from. Only the filters
    /// given are in the query, so each reads its index: a session's or an agent's rows by
    /// `(session_id | agent_id, created_at_ms)`, a time window by `created_at_ms`.
    pub async fn prompt_parts_summed(
        &self,
        filter: &PromptPartsFilter,
    ) -> Result<(Vec<PromptSourceShare>, u32), DaemonError> {
        let sql = summary_query(filter);
        let sums = bind_filter(sqlx::query(sqlx::AssertSqlSafe(sql)), filter)
            .fetch_all(self.pool())
            .await?;
        let (mut shares, mut invocations) = (Vec::with_capacity(sums.len()), 0_i64);
        for row in &sums {
            let (tokens, parts, estimated, firsts): (i64, i64, i64, i64) = (
                row.try_get("tokens")?,
                row.try_get("parts")?,
                row.try_get("estimated")?,
                row.try_get("firsts")?,
            );
            invocations = invocations.saturating_add(firsts);
            shares.push(PromptSourceShare {
                category: unword(row.try_get("source")?)?,
                item: row.try_get("origin_item")?,
                tokens: u64::try_from(tokens).unwrap_or(0),
                parts: u32::try_from(parts).unwrap_or(u32::MAX),
                percent: 0.0,
                estimated: estimated != 0,
            });
        }
        Ok((shares, u32::try_from(invocations).unwrap_or(u32::MAX)))
    }
}

/// The summary's query, its sums by source and item, with a `WHERE` of the filters `filter`
/// holds, bound in the order of [`bind_filter`]. Each invocation's first part (ordinal 0) is
/// counted in `firsts`, so the invocations are counted in the same pass.
fn summary_query(filter: &PromptPartsFilter) -> String {
    let mut clauses = vec![
        "NOT EXISTS (SELECT 1 FROM invocations i WHERE i.id = p.invocation_id AND i.is_demo = 1)",
    ];
    if filter.agent_id.is_some() {
        clauses.push("p.agent_id = ?");
    }
    if filter.session_id.is_some() {
        clauses.push("p.session_id = ?");
    }
    if filter.since_utc_ms.is_some() {
        clauses.push("p.created_at_ms >= ?");
    }
    let filtered = clauses.join(" AND ");
    format!(
        "SELECT p.source, p.origin_item, SUM(p.token_count) AS tokens, COUNT(*) AS parts,
            MAX(p.count_method = 'estimated') AS estimated, SUM(p.ordinal = 0) AS firsts
         FROM prompt_parts p WHERE {filtered} GROUP BY p.source, p.origin_item"
    )
}

fn bind_filter<'q>(
    mut query: sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments>,
    filter: &'q PromptPartsFilter,
) -> sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments> {
    if let Some(agent) = &filter.agent_id {
        query = query.bind(agent.as_str());
    }
    if let Some(session) = &filter.session_id {
        query = query.bind(session.as_str());
    }
    if let Some(since) = filter.since_utc_ms {
        query = query.bind(since);
    }
    query
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_contracts::WorkspacePaths;
    use tempfile::TempDir;

    /// Every index of the table serves a query (SEEN review 6): the run route reads
    /// `idx_prompt_parts_run`, and each filter of the summary its own index.
    #[tokio::test]
    async fn each_query_reads_an_index_of_its_own() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let db = WorkspaceDb::connect(&WorkspacePaths::of(tmp.path()).store_db).await?;
        let detail = |rows: Vec<SqliteRow>| -> Result<String, sqlx::Error> {
            let details: Vec<String> = (rows.iter())
                .map(|r| r.try_get::<String, _>("detail"))
                .collect::<Result<_, _>>()?;
            Ok(details.join(" | "))
        };
        let filter = |agent: bool, session: bool| PromptPartsFilter {
            agent_id: agent.then(|| "agt".to_owned()),
            session_id: session.then(|| "ses".to_owned()),
            since_utc_ms: Some(0),
        };
        for (f, index) in [
            (filter(false, true), "idx_prompt_parts_session"),
            (filter(true, false), "idx_prompt_parts_agent"),
            (filter(false, false), "idx_prompt_parts_created"),
        ] {
            let sql = format!("EXPLAIN QUERY PLAN {}", summary_query(&f));
            let explained = sqlx::query(sqlx::AssertSqlSafe(sql));
            let plan = detail(bind_filter(explained, &f).fetch_all(db.pool()).await?)?;
            assert!(plan.contains(index), "{index}: {plan}");
        }
        let run =
            sqlx::query("EXPLAIN QUERY PLAN SELECT * FROM prompt_parts p WHERE p.run_id = ?1")
                .bind("run")
                .fetch_all(db.pool())
                .await?;
        let run = detail(run)?;
        assert!(run.contains("idx_prompt_parts_run"), "{run}");
        Ok(())
    }

    #[tokio::test]
    async fn prompt_parts_target_selects_single_invocation_or_run_with_optional_node()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let db = WorkspaceDb::connect(&WorkspacePaths::of(tmp.path()).store_db).await?;
        let section = word(&flow_contracts::PromptSection::System)?;
        let source = word(&flow_contracts::PromptPartSourceCategory::Agent)?;
        let origin = word(&flow_contracts::PromptPartOrigin::AgentSystem)?;
        let method = word(&flow_contracts::TokenCountMethod::Counted)?;
        for (inv_id, run_id, node_id, tokens, created_at_ms) in [
            ("inv_1", "run_a", "node_x", 100_i64, 10_i64),
            ("inv_2", "run_a", "node_y", 200_i64, 20_i64),
            ("inv_3", "run_b", "node_x", 300_i64, 30_i64),
        ] {
            sqlx::query(
                "INSERT INTO prompt_parts (
                    invocation_id, ordinal, run_id, node_id, agent_id, section, source, origin,
                    token_count, count_method, char_count, created_at_ms
                 ) VALUES (?1, 0, ?2, ?3, 'agt_1', ?4, ?5, ?6, ?7, ?8, 10, ?9)",
            )
            .bind(inv_id)
            .bind(run_id)
            .bind(node_id)
            .bind(&section)
            .bind(&source)
            .bind(&origin)
            .bind(tokens)
            .bind(&method)
            .bind(created_at_ms)
            .execute(db.pool())
            .await?;
        }

        let single = db
            .prompt_parts_of(PromptPartsTarget::Invocation("inv_2"))
            .await?;
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].invocation_id, "inv_2");
        assert_eq!(single[0].parts[0].tokens, 200);

        let all_run_a = db
            .prompt_parts_of(PromptPartsTarget::Run {
                run_id: "run_a",
                node_id: None,
            })
            .await?;
        let ids: Vec<&str> = all_run_a.iter().map(|s| s.invocation_id.as_str()).collect();
        assert_eq!(ids, vec!["inv_1", "inv_2"]);

        let filtered_run_a = db
            .prompt_parts_of(PromptPartsTarget::Run {
                run_id: "run_a",
                node_id: Some("node_y"),
            })
            .await?;
        assert_eq!(filtered_run_a.len(), 1);
        assert_eq!(filtered_run_a[0].invocation_id, "inv_2");

        let missing = db
            .prompt_parts_of(PromptPartsTarget::Invocation("inv_none"))
            .await?;
        assert!(missing.is_empty());
        Ok(())
    }
}
