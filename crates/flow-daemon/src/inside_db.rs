#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The inside of a run in the workspace store (`<workspace>/.prometheon/store.db`, HC8): the
//! sub-agents a CLI started inside one invocation (`sub_runs`), the processes kept below it
//! (`run_processes`) and four nullable `invocations` columns that say what was recorded.
//!
//! A running invocation has no `invocations` row until it ends, so `invocation_id` names no
//! foreign key here. Rows of an invocation that never got its row (the daemon stopped in mid-run)
//! are the ones whose `invocation_id` has no `invocations` row; nothing marks them in the store.
//! A reader takes such a sub-agent that is still active, once its invocation is not live, as
//! stopped with its run (`SubRunState::at_run_end(true)`).
//!
//! Texts are stored with every key-shaped value replaced by `[secret removed]`, as an
//! invocation's are (`mask_secrets`, before any cut). A text over 64 KB keeps its first 64 KB in
//! the row and goes whole to the workspace CAS, as an invocation's do.

use std::path::Path;

use flow_contracts::{
    LibraryItemId, LiveToolCall, NodeId, PROCESS_COMMAND_MAX_CHARS, ProcessEndedBy, RunId,
    RunProcessRecord, SubAgentTokenAccounting, SubRunDetailResponse, SubRunId, SubRunRecord,
    SubRunTokens,
};
use flow_engine::{mask_json_text, mask_secrets};
use serde::de::DeserializeOwned;
use sqlx::{Row, sqlite::SqliteRow};

use crate::{
    WorkspaceDb,
    error::DaemonError,
    invocations_db::{offload_opt, wire_name},
    invocations_routes::blob_ref,
};

/// What an invocation's row says about its inside: the four nullable `invocations` columns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InvocationInsideColumns {
    /// Sub-agents seen, at every depth. `None`: not recorded (a run from before these columns),
    /// which never means zero.
    pub sub_agent_count: Option<u32>,
    /// The invocation's standing toward its sub-agents' tokens.
    pub accounting: Option<SubAgentTokenAccounting>,
    /// The agent's sub-agents switch after the merge of layers. `None`: no layer set it.
    pub sub_agents_setting: Option<bool>,
    /// Processes worth keeping that were over the limit and are not listed.
    pub processes_more: Option<u32>,
}

fn int(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn count(row: &SqliteRow, column: &str) -> Result<Option<u64>, DaemonError> {
    let value: Option<i64> = row.try_get(column)?;
    Ok(value.map(|n| u64::try_from(n).unwrap_or(0)))
}

fn small(row: &SqliteRow, column: &str) -> Result<Option<u32>, DaemonError> {
    let value: Option<i64> = row.try_get(column)?;
    Ok(value.map(|n| u32::try_from(n).unwrap_or(u32::MAX)))
}

/// A kept process that a run left running, with the invocation and the run it belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeftRunningProcess {
    pub invocation_id: String,
    pub run_id: RunId,
    pub process: RunProcessRecord,
}

/// A unit enum from the snake_case name it was stored under.
fn wire<T: DeserializeOwned>(name: String) -> Result<T, DaemonError> {
    Ok(serde_json::from_value(serde_json::Value::String(name))?)
}

/// Refuses a `command` that cannot be a program name: longer than
/// [`PROCESS_COMMAND_MAX_CHARS`] characters, holding a NUL or a line break, a path separator
/// (`/`, `\`: the caller stores the name after the last one) or an argument (a space followed
/// by `-`). A name with spaces ("Code Helper (Renderer)") passes. Refused, not cut: a cut would
/// keep the start of whatever came, which for a command line is the part with its arguments.
/// The text is not repeated in the error.
fn check_command(command: &str) -> Result<(), DaemonError> {
    if command.chars().count() > PROCESS_COMMAND_MAX_CHARS
        || command.contains(['\0', '\n', '\r', '/', '\\'])
        || command.contains(" -")
    {
        return Err(DaemonError::Unprocessable(format!(
            "a watched process is stored by its program name only: one line of at most \
             {PROCESS_COMMAND_MAX_CHARS} characters, without a path or an argument"
        )));
    }
    Ok(())
}

/// A `run_processes` row as its record.
fn process_from_row(row: &SqliteRow) -> Result<RunProcessRecord, DaemonError> {
    let ended_by: Option<String> = row.try_get("ended_by")?;
    Ok(RunProcessRecord {
        pid: small(row, "pid")?.unwrap_or(0),
        parent_pid: small(row, "parent_pid")?,
        start_token: row.try_get("start_token")?,
        kind: wire(row.try_get("kind")?)?,
        command: row.try_get("command")?,
        first_seen_utc_ms: row.try_get("first_seen_utc_ms")?,
        last_seen_utc_ms: row.try_get("last_seen_utc_ms")?,
        left_running: row.try_get::<i64, _>("left_running")? != 0,
        ended_by: ended_by.map(wire).transpose()?,
    })
}

/// A `sub_runs` row as its record; `prompt` and `result` only `with_texts`.
fn sub_run_from_row(row: &SqliteRow, with_texts: bool) -> Result<SubRunRecord, DaemonError> {
    let reported: i64 = row.try_get("tokens_reported")?;
    let tokens = if reported == 0 {
        None
    } else {
        Some(SubRunTokens {
            input_tokens: count(row, "input_tokens")?,
            output_tokens: count(row, "output_tokens")?,
            cached_input_tokens: count(row, "cached_input_tokens")?,
            cache_write_tokens: count(row, "cache_write_tokens")?,
            reasoning_tokens: count(row, "reasoning_tokens")?,
            total_tokens: count(row, "total_tokens")?,
            cost_usd: row.try_get("cost_usd")?,
        })
    };
    let id: String = row.try_get("id")?;
    let invocation_id: String = row.try_get("invocation_id")?;
    let mut record = SubRunRecord::started(
        SubRunId::new(id),
        invocation_id,
        row.try_get("started_at_utc_ms")?,
    );
    let parent: Option<String> = row.try_get("parent_sub_run_id")?;
    record.parent_sub_run_id = parent.map(SubRunId::new);
    record.depth = small(row, "depth")?.unwrap_or(1);
    record.cli_ref = row.try_get("cli_ref")?;
    record.kind = row.try_get("kind")?;
    record.name = row.try_get("name")?;
    let library_item: Option<String> = row.try_get("library_item_id")?;
    record.library_item_id = library_item.map(LibraryItemId::new);
    record.task = row.try_get("task")?;
    if with_texts {
        record.prompt = row.try_get("prompt")?;
        record.result = row.try_get("result")?;
    }
    record.state = wire(row.try_get("state")?)?;
    record.mode = wire(row.try_get("mode")?)?;
    record.ended_at_utc_ms = row.try_get("ended_at_utc_ms")?;
    record.tokens = tokens;
    record.tokens_incomplete = row.try_get::<i64, _>("tokens_incomplete")? != 0;
    record.model = row.try_get("model")?;
    record.tool_calls = small(row, "tool_calls")?;
    Ok(record)
}

impl WorkspaceDb {
    /// Writes one sub-agent whole, replacing what was stored under its id, so the run path sends
    /// the same record again as it changes. Its tool calls and transcript are kept with it; its
    /// prompt, result and transcript over 64 KB keep a prefix in the row and go whole to the
    /// CAS at `assets_dir`, recorded as produced by `node_id`.
    pub async fn upsert_sub_run(
        &self,
        assets_dir: Option<&Path>,
        node_id: &NodeId,
        record: &SubRunRecord,
        tool_calls: &[LiveToolCall],
        transcript: Option<&str>,
    ) -> Result<(), DaemonError> {
        let id = record.id.as_str();
        let (prompt, prompt_hash, prompt_size) = offload_opt(
            self,
            assets_dir,
            node_id,
            &format!("{id}.prompt.txt"),
            "text/plain",
            record.prompt.as_deref(),
        )
        .await?;
        let (result, result_hash, result_size) = offload_opt(
            self,
            assets_dir,
            node_id,
            &format!("{id}.result.md"),
            "text/markdown",
            record.result.as_deref(),
        )
        .await?;
        let (transcript, transcript_hash, transcript_size) = offload_opt(
            self,
            assets_dir,
            node_id,
            &format!("{id}.transcript.txt"),
            "text/plain",
            transcript,
        )
        .await?;
        let tokens = record.tokens.unwrap_or_default();
        let masked = |text: Option<&str>| text.map(|t| mask_secrets(t).into_owned());
        let (kind, name, task) = (
            masked(record.kind.as_deref()),
            masked(record.name.as_deref()),
            masked(record.task.as_deref()),
        );
        let (model, cli_ref) = (
            masked(record.model.as_deref()),
            masked(record.cli_ref.as_deref()),
        );
        let tool_calls_json = mask_json_text(&serde_json::to_string(tool_calls)?).into_owned();
        sqlx::query(
            "INSERT OR REPLACE INTO sub_runs (id, invocation_id, parent_sub_run_id, depth, cli_ref,
                kind, name, library_item_id, task, prompt, prompt_blob_hash, prompt_size_bytes,
                result, result_blob_hash, result_size_bytes, state, mode, started_at_utc_ms,
                ended_at_utc_ms, tokens_reported, input_tokens, output_tokens,
                cached_input_tokens, cache_write_tokens, reasoning_tokens, total_tokens, cost_usd,
                tokens_incomplete, model, tool_calls, tool_calls_json, transcript,
                transcript_blob_hash, transcript_size_bytes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33,
                ?34)",
        )
        .bind(id)
        .bind(&record.invocation_id)
        .bind(record.parent_sub_run_id.as_ref().map(SubRunId::as_str))
        .bind(i64::from(record.depth))
        .bind(cli_ref)
        .bind(kind)
        .bind(name)
        .bind(record.library_item_id.as_ref().map(LibraryItemId::as_str))
        .bind(task)
        .bind(prompt)
        .bind(prompt_hash.map(|h| h.0))
        .bind(prompt_size.map(int))
        .bind(result)
        .bind(result_hash.map(|h| h.0))
        .bind(result_size.map(int))
        .bind(wire_name(&record.state))
        .bind(wire_name(&record.mode))
        .bind(record.started_at_utc_ms)
        .bind(record.ended_at_utc_ms)
        .bind(i64::from(record.tokens.is_some()))
        .bind(tokens.input_tokens.map(int))
        .bind(tokens.output_tokens.map(int))
        .bind(tokens.cached_input_tokens.map(int))
        .bind(tokens.cache_write_tokens.map(int))
        .bind(tokens.reasoning_tokens.map(int))
        .bind(tokens.total_tokens.map(int))
        .bind(tokens.cost_usd)
        .bind(i64::from(record.tokens_incomplete))
        .bind(model)
        .bind(record.tool_calls.map(i64::from))
        .bind(tool_calls_json)
        .bind(transcript)
        .bind(transcript_hash.map(|h| h.0))
        .bind(transcript_size.map(int))
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// The sub-agents of one invocation without prompt and result, parents before children.
    pub async fn list_sub_runs(
        &self,
        invocation_id: &str,
    ) -> Result<Vec<SubRunRecord>, DaemonError> {
        let rows = sqlx::query(
            "SELECT id, invocation_id, parent_sub_run_id, depth, cli_ref, kind, name,
                library_item_id, task, state, mode, started_at_utc_ms, ended_at_utc_ms,
                tokens_reported, input_tokens, output_tokens, cached_input_tokens,
                cache_write_tokens, reasoning_tokens, total_tokens, cost_usd, tokens_incomplete,
                model, tool_calls
             FROM sub_runs WHERE invocation_id = ?1
             ORDER BY depth ASC, started_at_utc_ms ASC, id ASC",
        )
        .bind(invocation_id)
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|row| sub_run_from_row(row, false))
            .collect()
    }

    /// One sub-agent in full: its prompt, result, tool calls and transcript, each text over
    /// 64 KB cut in place with its blob. `None`: no such sub-agent in this workspace.
    pub async fn get_sub_run(
        &self,
        id: &SubRunId,
    ) -> Result<Option<SubRunDetailResponse>, DaemonError> {
        let Some(row) = sqlx::query("SELECT * FROM sub_runs WHERE id = ?1")
            .bind(id.as_str())
            .fetch_optional(self.pool())
            .await?
        else {
            return Ok(None);
        };
        let blob = |hash: &str, size: &str, mime: &str| -> Result<_, DaemonError> {
            let size = count(&row, size)?.unwrap_or(0);
            let hash: Option<String> = row.try_get(hash)?;
            Ok(hash.map(|h| blob_ref(h, size, mime)))
        };
        let tool_calls: String = row.try_get("tool_calls_json")?;
        Ok(Some(SubRunDetailResponse {
            sub_run: sub_run_from_row(&row, true)?,
            prompt_blob: blob("prompt_blob_hash", "prompt_size_bytes", "text/plain")?,
            result_blob: blob("result_blob_hash", "result_size_bytes", "text/markdown")?,
            tool_calls: serde_json::from_str(&tool_calls)?,
            transcript: row.try_get("transcript")?,
            transcript_blob: blob(
                "transcript_blob_hash",
                "transcript_size_bytes",
                "text/plain",
            )?,
        }))
    }

    /// Writes the given processes of one invocation in one transaction, each replacing the row
    /// of the same `pid` and `first_seen_utc_ms`. A `command` that cannot be a program name is
    /// refused and nothing is written.
    pub async fn upsert_run_processes(
        &self,
        invocation_id: &str,
        processes: &[RunProcessRecord],
    ) -> Result<(), DaemonError> {
        for process in processes {
            check_command(&process.command)?;
        }
        let mut tx = self.pool().begin().await?;
        for p in processes {
            sqlx::query(
                "INSERT OR REPLACE INTO run_processes (invocation_id, pid, first_seen_utc_ms,
                    parent_pid, start_token, kind, command, last_seen_utc_ms, left_running,
                    ended_by)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )
            .bind(invocation_id)
            .bind(i64::from(p.pid))
            .bind(p.first_seen_utc_ms)
            .bind(p.parent_pid.map(i64::from))
            .bind(p.start_token.as_deref())
            .bind(wire_name(&p.kind))
            .bind(mask_secrets(&p.command).as_ref())
            .bind(p.last_seen_utc_ms)
            .bind(i64::from(p.left_running))
            .bind(p.ended_by.as_ref().and_then(wire_name))
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// The kept processes of one invocation, the one seen first first.
    pub async fn list_run_processes(
        &self,
        invocation_id: &str,
    ) -> Result<Vec<RunProcessRecord>, DaemonError> {
        let rows = sqlx::query(
            "SELECT pid, parent_pid, start_token, kind, command, first_seen_utc_ms,
                last_seen_utc_ms, left_running, ended_by
             FROM run_processes WHERE invocation_id = ?1
             ORDER BY first_seen_utc_ms ASC, pid ASC",
        )
        .bind(invocation_id)
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(process_from_row).collect()
    }

    /// The kept processes left running that may still run, of runs that are neither queued nor
    /// running: `ended_by` empty, or `run`, which is only the forecast written before the run's
    /// cleanup from the row's last listing. A row whose invocation has no row yet (it still goes
    /// on, or a stopped daemon cut it) is never listed: its run is not known.
    pub async fn list_left_running_processes(
        &self,
    ) -> Result<Vec<LeftRunningProcess>, DaemonError> {
        let rows = sqlx::query(
            "SELECT p.invocation_id, i.run_id, p.pid, p.parent_pid, p.start_token, p.kind,
                p.command, p.first_seen_utc_ms, p.last_seen_utc_ms, p.left_running, p.ended_by
             FROM run_processes p
             JOIN invocations i ON i.id = p.invocation_id
             JOIN runs r ON r.id = i.run_id
             WHERE p.left_running = 1 AND (p.ended_by IS NULL OR p.ended_by = ?1)
                AND r.status NOT IN ('Queued', 'Running')
             ORDER BY p.first_seen_utc_ms ASC, p.pid ASC",
        )
        .bind(wire_name(&ProcessEndedBy::Run))
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|row| -> Result<LeftRunningProcess, DaemonError> {
                let run_id: String = row.try_get("run_id")?;
                Ok(LeftRunningProcess {
                    invocation_id: row.try_get("invocation_id")?,
                    run_id: RunId::new(run_id),
                    process: process_from_row(row)?,
                })
            })
            .collect()
    }

    /// Sets `ended_by` of the row `left` was read from, only while that row still says what it
    /// said then (left running, the same `ended_by` and start token). `false`: it changed.
    pub async fn mark_run_process_ended(
        &self,
        left: &LeftRunningProcess,
        by: ProcessEndedBy,
    ) -> Result<bool, DaemonError> {
        let p = &left.process;
        let res = sqlx::query(
            "UPDATE run_processes SET ended_by = ?1
             WHERE invocation_id = ?2 AND pid = ?3 AND first_seen_utc_ms = ?4
                AND left_running = 1 AND ended_by IS ?5 AND start_token IS ?6",
        )
        .bind(wire_name(&by))
        .bind(&left.invocation_id)
        .bind(i64::from(p.pid))
        .bind(p.first_seen_utc_ms)
        .bind(p.ended_by.as_ref().and_then(wire_name))
        .bind(p.start_token.as_deref())
        .execute(self.pool())
        .await?;
        Ok(res.rows_affected() > 0)
    }

    /// Sets the inside columns of an invocation's row that `columns` knows: a `None` keeps what
    /// the row holds, so a caller that knows one column cannot blank the others. No column can
    /// be set back to NULL here, which is right: each of the four is written once it is known,
    /// and NULL only ever means that it was never known. Run it AFTER `record_invocation`
    /// (`record_invocation_with_assets`, whose one caller is `invocation_runner.rs::persist`):
    /// that write replaces the row and clears all four. `false`: the invocation has no row.
    pub async fn record_invocation_inside(
        &self,
        invocation_id: &str,
        columns: &InvocationInsideColumns,
    ) -> Result<bool, DaemonError> {
        let res = sqlx::query(
            "UPDATE invocations SET sub_agent_count = COALESCE(?1, sub_agent_count),
                sub_agent_accounting = COALESCE(?2, sub_agent_accounting),
                sub_agents_setting = COALESCE(?3, sub_agents_setting),
                processes_more = COALESCE(?4, processes_more)
             WHERE id = ?5",
        )
        .bind(columns.sub_agent_count.map(i64::from))
        .bind(columns.accounting.as_ref().and_then(wire_name))
        .bind(columns.sub_agents_setting.map(i64::from))
        .bind(columns.processes_more.map(i64::from))
        .bind(invocation_id)
        .execute(self.pool())
        .await?;
        Ok(res.rows_affected() > 0)
    }

    /// The four inside columns of an invocation's row. `None`: the invocation has no row.
    pub async fn invocation_inside_columns(
        &self,
        invocation_id: &str,
    ) -> Result<Option<InvocationInsideColumns>, DaemonError> {
        let Some(row) = sqlx::query(
            "SELECT sub_agent_count, sub_agent_accounting, sub_agents_setting, processes_more
             FROM invocations WHERE id = ?1",
        )
        .bind(invocation_id)
        .fetch_optional(self.pool())
        .await?
        else {
            return Ok(None);
        };
        let accounting: Option<String> = row.try_get("sub_agent_accounting")?;
        let setting: Option<i64> = row.try_get("sub_agents_setting")?;
        Ok(Some(InvocationInsideColumns {
            sub_agent_count: small(&row, "sub_agent_count")?,
            accounting: accounting.map(wire).transpose()?,
            sub_agents_setting: setting.map(|n| n != 0),
            processes_more: small(&row, "processes_more")?,
        }))
    }
}
