//! Invocation records in the workspace store (`<workspace>/.prometheon/store.db`, HC8): one row
//! per invocation with its trace, immutable agent snapshot, >64 KB CAS blob offload refs, and its
//! tokens per model in `invocation_usage`.

use std::{borrow::Cow, path::Path};

use flow_contracts::{
    AgentId, AssetHandle, AssetKind, AssetStore, Blake3Hash, CardId, ComposedPromptBundle,
    ComposedPromptPart, EnvAuditSummary, HarnessId, NodeId, PromptPartOrigin, PromptPartRecord,
    PromptSection, ReportedTokens, SessionId, TokenUsage, TurnId,
    session_runtime::{InvocationPlan, InvocationResult},
};
use flow_engine::{
    ARTIFACT_DB_MAX_BYTES, mask_json_text, mask_secrets, snapshot_from_agent_config,
    truncate_for_db_utf8, usage_rules::StepRun,
};
use flow_git_cas::FsAssetStore;
use serde::Serialize;

use crate::{WorkspaceDb, error::DaemonError};

/// The snake_case wire name of a unit enum value (`work`, `invalid_output`).
pub(crate) fn wire_name(value: &impl Serialize) -> Option<String> {
    serde_json::to_value(value)
        .ok()?
        .as_str()
        .map(str::to_owned)
}

fn json(value: &impl Serialize) -> String {
    let raw = serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned());
    mask_json_text(&raw).into_owned()
}

fn int(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

type OffloadOut = (Option<String>, Option<Blake3Hash>, Option<u64>);

pub(crate) async fn offload_opt(
    db: &WorkspaceDb,
    assets: Option<&Path>,
    node: &NodeId,
    name: &str,
    mime: &str,
    text: Option<&str>,
) -> Result<OffloadOut, DaemonError> {
    let Some(raw_text) = text else {
        return Ok((None, None, None));
    };
    let masked = mask_secrets(raw_text);
    let t = masked.as_ref();
    if t.len() <= ARTIFACT_DB_MAX_BYTES {
        return Ok((Some(masked.into_owned()), None, None));
    }
    let hash = match assets {
        Some(dir) => {
            let handle = FsAssetStore::new(dir)
                .put_bytes(t.as_bytes(), name, AssetKind::Text, mime, node)
                .await
                .map_err(DaemonError::Contract)?;
            db.insert_asset(&handle).await?;
            Some(handle.hash)
        }
        None => None,
    };
    Ok((
        Some(truncate_for_db_utf8(t).to_owned()),
        hash,
        Some(u64::try_from(t.len()).unwrap_or(u64::MAX)),
    ))
}

/// The prompt's parts as the CLI got them: the words its class puts in front of every prompt
/// (Antigravity's Git note, [`sent_before_prompt`]) as the first system part, sourced to the CLI,
/// then the plan's own. The class adds those words to the command line itself, so the record
/// and the bytes sent stay one. Any other CLI's prompt is the plan's, untouched.
///
/// [`sent_before_prompt`]: flow_harnesses::classes::antigravity::sent_before_prompt
pub(crate) fn prompt_as_sent<'a>(
    prompt: &'a ComposedPromptBundle,
    provider: &HarnessId,
) -> Cow<'a, ComposedPromptBundle> {
    let Some(note) = flow_harnesses::classes::antigravity::sent_before_prompt(provider) else {
        return Cow::Borrowed(prompt);
    };
    let mut sent = prompt.clone();
    let part = ComposedPromptPart {
        origin: PromptPartOrigin::RuntimeFooter,
        source: Some(provider.as_str().to_owned()),
        content: note.to_owned(),
    };
    sent.system_parts.insert(0, part);
    Cow::Owned(sent)
}

async fn prepare_prompt(
    db: &WorkspaceDb,
    assets: Option<&Path>,
    plan: &InvocationPlan,
) -> Result<
    (
        ComposedPromptBundle,
        Vec<PromptPartRecord>,
        Option<Blake3Hash>,
        Option<u64>,
    ),
    DaemonError,
> {
    let prompt = prompt_as_sent(&plan.prompt, &plan.agent_snapshot.provider);
    let has_main = prompt.main_parts.iter().any(|p| !p.content.is_empty());
    let joined = prompt
        .system_parts
        .iter()
        .chain(&prompt.main_parts)
        .map(|p| p.content.as_str())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    let full_owned;
    let full = if !has_main && !plan.invocation.prompt.is_empty() {
        if joined.is_empty() {
            plan.invocation.prompt.as_str()
        } else {
            full_owned = format!("{joined}\n\n{}", plan.invocation.prompt);
            full_owned.as_str()
        }
    } else if joined.is_empty() {
        plan.invocation.prompt.as_str()
    } else {
        joined.as_str()
    };
    let (_, blob_hash, size_bytes) = offload_opt(
        db,
        assets,
        &plan.node_id,
        &format!("{}.prompt.txt", plan.invocation_id),
        "text/plain",
        Some(full),
    )
    .await?;
    let (mut sys, mut main, mut records) = (Vec::new(), Vec::new(), Vec::new());
    let parts = prompt
        .system_parts
        .iter()
        .map(|p| (PromptSection::System, p))
        .chain(prompt.main_parts.iter().map(|p| (PromptSection::Main, p)));
    for (idx, (section, part)) in parts.enumerate() {
        let name = format!("{}.prompt-part-{idx}.txt", plan.invocation_id);
        let (preview, hash, oversized) = offload_opt(
            db,
            assets,
            &plan.node_id,
            &name,
            "text/plain",
            Some(&part.content),
        )
        .await?;
        let content = preview.unwrap_or_default();
        let len = u64::try_from(content.len()).unwrap_or(u64::MAX);
        let source = part.source.as_deref().map(|s| mask_secrets(s).into_owned());
        records.push(PromptPartRecord {
            section,
            origin: part.origin,
            source: source.clone(),
            content: content.clone(),
            truncated: oversized.is_some(),
            size_bytes: Some(oversized.unwrap_or(len)),
            blob_hash: hash,
        });
        let stored = ComposedPromptPart {
            origin: part.origin,
            source,
            content,
        };
        if section == PromptSection::System {
            sys.push(stored);
        } else {
            main.push(stored);
        }
    }
    let bundle = ComposedPromptBundle {
        system_parts: sys,
        main_parts: main,
        warnings: prompt
            .warnings
            .iter()
            .map(|w| mask_secrets(w).into_owned())
            .collect(),
    };
    Ok((bundle, records, blob_hash, size_bytes))
}

impl WorkspaceDb {
    /// The runs the store recorded in turn `turn_id` of session `session_id` (each once it
    /// ended), oldest first, with what their usage records reported: what each agent of the
    /// step spent there is read from them ([`flow_engine::usage_rules::agent_step_figures`]).
    /// A row with no agent is left out.
    pub async fn step_runs(
        &self,
        session_id: &SessionId,
        turn_id: &TurnId,
    ) -> Result<Vec<StepRun>, DaemonError> {
        use sqlx::Row;
        let rows = sqlx::query(
            "SELECT i.id, i.node_id, i.agent_id, i.card_id, i.iteration, i.kind, i.succeeded,
                i.error_class, i.started_at_utc_ms, i.duration_ms, i.input_tokens,
                i.output_tokens, u.invocation_id AS usage_id, u.input_tokens AS reported_input,
                u.output_tokens AS reported_output, u.cached_tokens AS reported_cached
             FROM invocations AS i LEFT JOIN usage_records AS u ON u.invocation_id = i.id
             WHERE i.session_id = ?1 AND i.turn_id = ?2 AND i.agent_id IS NOT NULL
             ORDER BY i.started_at_utc_ms, i.id",
        )
        .bind(session_id.as_str())
        .bind(turn_id.as_str())
        .fetch_all(self.pool())
        .await?;
        let unsigned = |v: i64| u64::try_from(v).unwrap_or(0);
        let word = |row: &sqlx::sqlite::SqliteRow, col: &str| {
            let raw: Option<String> = row.try_get(col)?;
            Ok::<_, sqlx::Error>(raw.filter(|s| !s.is_empty()))
        };
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let reported = match word(&row, "usage_id")? {
                None => None,
                Some(_) => Some(ReportedTokens {
                    input_tokens: crate::usage_db::tokens(&row, "reported_input")?,
                    output_tokens: crate::usage_db::tokens(&row, "reported_output")?,
                    cached_tokens: crate::usage_db::tokens(&row, "reported_cached")?,
                }),
            };
            let parse = |raw: Option<String>| raw.map(serde_json::Value::String);
            out.push(StepRun {
                invocation_id: row.try_get("id")?,
                agent_id: AgentId::new(row.try_get::<String, _>("agent_id")?),
                node_id: NodeId::new(row.try_get::<String, _>("node_id")?),
                card_id: word(&row, "card_id")?.map(CardId),
                iteration: u32::try_from(row.try_get::<i64, _>("iteration")?).unwrap_or(1),
                kind: parse(word(&row, "kind")?).and_then(|k| serde_json::from_value(k).ok()),
                succeeded: row.try_get::<i64, _>("succeeded")? != 0,
                error_class: (parse(word(&row, "error_class")?))
                    .and_then(|c| serde_json::from_value(c).ok()),
                started_at_utc_ms: row.try_get("started_at_utc_ms")?,
                duration_ms: unsigned(row.try_get("duration_ms")?),
                tokens: TokenUsage {
                    input_tokens: unsigned(row.try_get("input_tokens")?),
                    output_tokens: unsigned(row.try_get("output_tokens")?),
                },
                reported,
            });
        }
        Ok(out)
    }

    /// Adds `record` to the end of the stored output checks of invocation `invocation_id`
    /// (masked like the others), so the run's Inspect shows it with them.
    pub(crate) async fn add_output_check(
        &self,
        invocation_id: &str,
        record: &flow_contracts::OutputValidationRecord,
    ) -> Result<(), DaemonError> {
        sqlx::query(
            "UPDATE invocations SET output_validation_json = json_insert(
                CASE WHEN json_valid(output_validation_json) THEN output_validation_json
                     ELSE '[]' END, '$[#]', json(?1))
             WHERE id = ?2",
        )
        .bind(json(record))
        .bind(invocation_id)
        .execute(self.pool())
        .await?;
        Ok(())
    }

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
        self.record_invocation_with_assets(None, None, plan, result, None)
            .await
    }

    /// Stores how an invocation ran and ended, preserving an immutable agent snapshot and
    /// offloading >64 KB prompt, reasoning, and output payloads into the workspace CAS. The
    /// environment audit (variable names only) goes into the same row.
    pub async fn record_invocation_with_assets(
        &self,
        assets_dir: Option<&Path>,
        sealed_log: Option<&AssetHandle>,
        plan: &InvocationPlan,
        result: &InvocationResult,
        env_audit: Option<&EnvAuditSummary>,
    ) -> Result<(), DaemonError> {
        let (prompt_bundle, prompt_records, prompt_hash, prompt_size) =
            prepare_prompt(self, assets_dir, plan).await?;
        let (reasoning_text, reasoning_hash, reasoning_size) = offload_opt(
            self,
            assets_dir,
            &plan.node_id,
            &format!("{}.reasoning.txt", plan.invocation_id),
            "text/plain",
            result.reasoning_text.as_deref(),
        )
        .await?;
        let (final_text, output_hash, output_size) = offload_opt(
            self,
            assets_dir,
            &plan.node_id,
            &format!("{}.output.md", plan.invocation_id),
            "text/markdown",
            result.final_text.as_deref(),
        )
        .await?;
        let agent_def = snapshot_from_agent_config(&plan.agent_id, &plan.agent_snapshot);
        let (zero, usages) = (TokenUsage::default(), result.usage.iter().map(|u| u.usage));
        let total = usages.fold(zero, |sum, u| sum.saturating_add(&u));
        let costs = result.usage.iter().filter_map(|u| u.cost_usd);
        let cost = costs.reduce(|a, b| a + b);
        let cli_session_id = result.cli_session_id.as_deref().map(mask_secrets);
        let start_ref = plan.start_ref.as_deref().map(mask_secrets);
        let error_message = result.error_message.as_deref().map(mask_secrets);
        let meant_model = result.meant_model.as_deref().map(mask_secrets);
        let mut tx = self.pool().begin().await?;
        sqlx::query(
            "INSERT OR REPLACE INTO invocations (id, run_id, node_id, agent_id, iteration, is_demo,
                succeeded, started_at_utc_ms, duration_ms, input_tokens, output_tokens, cost_usd,
                incomplete_metrics, reasoning_text, kind, session_id, turn_id, card_id,
                parent_invocation_id, conversation_id, agent_snapshot_json, prompt_parts_json,
                first_output_at_utc_ms, cli_session_id, start_ref, output_validation_json,
                error_class, error_message, meant_harness_id, meant_model, moved_reason,
                cut_patch_artifact_id, stuck_json, final_text, log_blob_hash, log_size_bytes,
                agent_definition_snapshot_json, prompt_records_json, prompt_blob_hash,
                prompt_size_bytes, reasoning_blob_hash, reasoning_size_bytes,
                output_blob_hash, output_size_bytes, env_audit_json)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32,
                ?33, ?34, ?35, ?36, ?37, ?38, ?39, ?40, ?41, ?42, ?43, ?44)",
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
        .bind(reasoning_text.as_deref())
        .bind(wire_name(&plan.kind))
        .bind(plan.session_id.as_ref().map(|s| s.0.as_str()))
        .bind(plan.turn_id.as_ref().map(|t| t.0.as_str()))
        .bind(plan.card_id.as_ref().map(|c| c.0.as_str()))
        .bind(plan.parent_invocation_id.as_deref())
        .bind(plan.conversation_id.as_deref())
        .bind(json(&plan.agent_snapshot))
        .bind(json(&prompt_bundle))
        .bind(result.first_output_at_utc_ms)
        .bind(cli_session_id.as_deref())
        .bind(start_ref.as_deref())
        .bind(json(&result.output_validation))
        .bind(result.error_class.as_ref().and_then(wire_name))
        .bind(error_message.as_deref())
        .bind(result.meant_harness_id.as_ref().map(HarnessId::as_str))
        .bind(meant_model.as_deref())
        .bind(result.moved_reason.as_ref().and_then(wire_name))
        .bind(result.cut_patch_artifact_id.as_deref())
        .bind(result.stuck.as_ref().map(json))
        .bind(final_text.as_deref())
        .bind(sealed_log.map(|h| h.hash.as_str()))
        .bind(sealed_log.map(|h| int(h.size_bytes)))
        .bind(json(&agent_def))
        .bind(json(&prompt_records))
        .bind(prompt_hash.as_ref().map(Blake3Hash::as_str))
        .bind(prompt_size.map(int))
        .bind(reasoning_hash.as_ref().map(Blake3Hash::as_str))
        .bind(reasoning_size.map(int))
        .bind(output_hash.as_ref().map(Blake3Hash::as_str))
        .bind(output_size.map(int))
        .bind(env_audit.map(json))
        .execute(&mut *tx)
        .await?;
        for u in &result.usage {
            let model = mask_secrets(&u.model);
            sqlx::query(
                "INSERT OR REPLACE INTO invocation_usage (invocation_id, model, input_tokens, output_tokens,
                    cached_input_tokens, cache_write_tokens, reasoning_tokens, cost_usd)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )
            .bind(&plan.invocation_id)
            .bind(model.as_ref())
            .bind(int(u.usage.input_tokens))
            .bind(int(u.usage.output_tokens))
            .bind(int(u.cached_input_tokens))
            .bind(int(u.cache_write_tokens))
            .bind(int(u.reasoning_tokens))
            .bind(u.cost_usd)
            .execute(&mut *tx)
            .await?;
        }
        // Its usage record, in the same transaction (FTR-USAGE).
        crate::usage_db::insert_record(&mut tx, plan, result).await?;
        tx.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::{CliHarnessBackend, ComposedPromptBundle, ComposedPromptPart};
    use flow_harnesses::classes::{AntigravityHarness, ClaudeCodeHarness};

    use super::*;

    /// m3: an Antigravity run's record starts with the Git note its class puts in front of every
    /// prompt, so the parts, joined, are the `--prompt=` value it got byte for byte; any other
    /// CLI's parts are the plan's own.
    #[test]
    fn an_antigravity_prompt_is_recorded_with_the_note_the_cli_was_sent() {
        let part = |origin, content: &str| ComposedPromptPart {
            origin,
            source: None,
            content: content.to_owned(),
        };
        let plan = ComposedPromptBundle {
            system_parts: vec![part(PromptPartOrigin::AgentSystem, "sys")],
            main_parts: vec![part(PromptPartOrigin::MainTemplate, "-dash")],
            warnings: Vec::new(),
        };
        let agy = AntigravityHarness.harness_id();
        let sent = prompt_as_sent(&plan, &agy);
        let first = sent.system_parts.first();
        let first = first.map(|p| (p.origin, p.source.as_deref()));
        assert_eq!(
            first,
            Some((PromptPartOrigin::RuntimeFooter, Some("Antigravity")))
        );
        assert_eq!(sent.system_parts.len(), 2);
        assert_eq!(sent.main_parts, plan.main_parts);
        let joined: Vec<&str> = (sent.system_parts.iter().chain(&sent.main_parts))
            .map(|p| p.content.as_str())
            .collect();
        let invocation = flow_contracts::AgentInvocation {
            model: None,
            effort: None,
            system_prompt: "sys".to_owned(),
            prompt: "-dash".to_owned(),
            conversation: flow_contracts::ConversationMode::Fresh,
            permissions: flow_contracts::ToolPermissions {
                read: true,
                edit: true,
                shell: false,
                web: false,
                library_item_ids: Vec::new(),
            },
            working_dir: std::path::PathBuf::from("."),
            extra_dirs: Vec::new(),
            read_only_dirs: None,
            mcp_servers: Vec::new(),
            scratch_dir: std::path::PathBuf::from("scratch"),
            resume_session_id: None,
            fork_session: None,
            stdin_prompt: None,
            workspace_root: None,
            sub_agents: None,
        };
        let cmd = AntigravityHarness.build_invocation(&invocation);
        let want = format!("--prompt={}", joined.join("\n\n"));
        assert_eq!(cmd.args.last(), Some(&want));
        let claude = prompt_as_sent(&plan, &ClaudeCodeHarness.harness_id());
        assert!(matches!(claude, Cow::Borrowed(_)));
        assert_eq!(*claude, plan);
    }
}
