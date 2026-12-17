#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The agent tool service: answers the tool calls a running CLI makes on `POST /mcp`.
//!
//! A run proves who it is with a [`RunTicket`] issued here. Tickets live only in this process's
//! memory, keyed by their BLAKE3 digest (whose equality is constant time), and vanish when the
//! run revokes them, when they expire or when the daemon exits. They are never written to
//! SQLite, a file or a log (HC2). Every call that passes the grant check is logged in the
//! workspace store's `tool_calls` table; a result above 64 KB keeps a prefix in the row and its
//! full bytes in the workspace CAS (HC8).

use std::{
    collections::HashMap,
    num::NonZeroU32,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use flow_contracts::{
    AgentToolName, AgentToolResult, ArtifactRecord, ArtifactType, AssetKind, AssetStore,
    Blake3Hash, GetArtifactToolArgs, NodeId, OutputContract, OutputEvidence, RunId, RunTicket,
    SaveArtifactToolArgs, SessionId, SubmitOutputToolArgs, ToolCallRecord, ToolGrantSet, TurnId,
    WORKSPACE_DIR_NAME, is_safe_relative_path, now_utc_ms, projects_agents::SubmitOutputPayload,
};
use flow_engine::{
    artifact_rules::{ARTIFACT_DB_MAX_BYTES, truncate_for_db_utf8},
    output_checks::validate_submission,
};
use flow_git_cas::FsAssetStore;
use serde_json::Value;
use sqlx::Row;

use crate::{
    WorkspaceDb,
    error::DaemonError,
    workspace_stores::{WorkspaceStore, WorkspaceStores},
};

/// The tools this service answers. A granted tool outside this list is refused as a tool error.
pub const SERVED_TOOLS: [AgentToolName; 3] = [
    AgentToolName::SubmitOutput,
    AgentToolName::SaveArtifact,
    AgentToolName::GetArtifact,
];

/// Everything the service knows about the invocation a ticket stands for.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolContext {
    pub invocation_id: String,
    pub run_id: RunId,
    pub node_id: NodeId,
    pub session_id: Option<SessionId>,
    pub turn_id: Option<TurnId>,
    /// The invocation's workspace: every path a tool reads or writes stays inside it.
    pub workspace_root: PathBuf,
    pub grants: ToolGrantSet,
    /// What `submit_output` is checked against.
    pub output_contract: OutputContract,
}

struct TicketEntry {
    ctx: Arc<ToolContext>,
    expires_at: Instant,
    submit_attempts: u32,
    submitted: Option<SubmitOutputPayload>,
}

/// Why a call was not answered at all (as opposed to a tool error the agent reads).
#[derive(Debug)]
pub enum ToolCallError {
    /// No ticket, an unknown ticket or an expired one (401).
    Unauthorized,
    /// The ticket's grants do not include the tool (403).
    Forbidden(AgentToolName),
    Internal(DaemonError),
}

/// A tool's answer: the payload the agent reads, and whether it reports a failure.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolReply {
    pub payload: Value,
    pub is_error: bool,
}

impl ToolReply {
    fn ok(result: &AgentToolResult) -> Self {
        Self {
            payload: serde_json::to_value(result).unwrap_or(Value::Null),
            is_error: false,
        }
    }

    fn refused(reason: impl Into<String>) -> Self {
        let refused = AgentToolResult::Refused {
            reason: reason.into(),
        };
        Self {
            payload: serde_json::to_value(&refused).unwrap_or(Value::Null),
            is_error: true,
        }
    }
}

/// In-memory ticket store and dispatcher for agent tool calls.
#[derive(Clone, Default)]
pub struct AgentToolService {
    tickets: Arc<Mutex<HashMap<blake3::Hash, TicketEntry>>>,
}

fn digest(raw: &str) -> blake3::Hash {
    blake3::hash(raw.as_bytes())
}

impl AgentToolService {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<blake3::Hash, TicketEntry>> {
        self.tickets.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Issues a fresh ticket (244 bits from the OS CSPRNG) for `ctx`, valid for `ttl`.
    pub fn issue(&self, ctx: ToolContext, ttl: Duration) -> RunTicket {
        let (a, b) = (uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        let ticket = RunTicket::new(format!("ptk_{a}{b}"));
        let now = Instant::now();
        let mut tickets = self.lock();
        tickets.retain(|_, entry| entry.expires_at > now);
        tickets.insert(
            digest(ticket.expose()),
            TicketEntry {
                ctx: Arc::new(ctx),
                expires_at: now + ttl,
                submit_attempts: 0,
                submitted: None,
            },
        );
        ticket
    }

    /// Drops the ticket (the run's process exited) and returns the output it last handed in
    /// through an accepted `submit_output`.
    pub fn revoke(&self, ticket: &RunTicket) -> Option<SubmitOutputPayload> {
        self.lock()
            .remove(&digest(ticket.expose()))
            .and_then(|entry| entry.submitted)
    }

    /// The context of a live ticket; an expired ticket is dropped and answers `None`.
    #[must_use]
    pub fn context(&self, raw_ticket: &str) -> Option<Arc<ToolContext>> {
        let key = digest(raw_ticket);
        let mut tickets = self.lock();
        let live = tickets.get(&key)?.expires_at > Instant::now();
        if !live {
            tickets.remove(&key);
            return None;
        }
        tickets.get(&key).map(|entry| Arc::clone(&entry.ctx))
    }

    /// Runs one tool call for the ticket's invocation and logs it in the workspace store.
    pub async fn call(
        &self,
        workspaces: &WorkspaceStores,
        raw_ticket: &str,
        tool: AgentToolName,
        args: Value,
    ) -> Result<ToolReply, ToolCallError> {
        let ctx = self
            .context(raw_ticket)
            .ok_or(ToolCallError::Unauthorized)?;
        if !ctx.grants.tools.contains(&tool) {
            return Err(ToolCallError::Forbidden(tool));
        }
        let store = workspaces
            .open(&ctx.workspace_root)
            .await
            .map_err(ToolCallError::Internal)?;
        let started_at = now_utc_ms();
        let clock = Instant::now();
        let args_json = serde_json::to_string(&args).unwrap_or_default();
        let reply = match tool {
            AgentToolName::SubmitOutput => self.submit_output(raw_ticket, &ctx, args),
            AgentToolName::SaveArtifact => save_artifact(&store, &ctx, args).await,
            AgentToolName::GetArtifact => get_artifact(&ctx, args).await,
            AgentToolName::AskAgent
            | AgentToolName::AskUser
            | AgentToolName::StateGet
            | AgentToolName::StateSet
            | AgentToolName::OpenContext => {
                ToolReply::refused("This tool is not served by this daemon yet.")
            }
        };
        let result_text = serde_json::to_string(&reply.payload).unwrap_or_default();
        let duration_ms = u64::try_from(clock.elapsed().as_millis()).unwrap_or(u64::MAX);
        store
            .db()
            .insert_tool_call(
                &store.paths().assets,
                &ctx,
                tool,
                &args_json,
                &result_text,
                reply.is_error,
                started_at,
                duration_ms,
            )
            .await
            .map_err(ToolCallError::Internal)?;
        Ok(reply)
    }

    fn submit_output(&self, raw_ticket: &str, ctx: &ToolContext, args: Value) -> ToolReply {
        let args: SubmitOutputToolArgs = match serde_json::from_value(args) {
            Ok(args) => args,
            Err(err) => {
                return ToolReply::refused(format!("Invalid submit_output arguments: {err}"));
            }
        };
        let mut tickets = self.lock();
        let Some(entry) = tickets.get_mut(&digest(raw_ticket)) else {
            return ToolReply::refused("The ticket was revoked.");
        };
        entry.submit_attempts = entry.submit_attempts.saturating_add(1);
        let attempt = NonZeroU32::new(entry.submit_attempts).unwrap_or(NonZeroU32::MIN);
        let record = validate_submission(
            &ctx.output_contract,
            Some(&args.payload.output),
            OutputEvidence::default(),
            attempt,
        );
        if record.passed {
            entry.submitted = Some(args.payload);
            return ToolReply::ok(&AgentToolResult::Accepted);
        }
        ToolReply {
            payload: serde_json::to_value(&record).unwrap_or(Value::Null),
            is_error: true,
        }
    }
}

/// Resolves `rel` inside `root`, refusing absolute paths, `..`, the `.prometheon` store, paths
/// outside `writable` (when it is not empty) and symlinks that lead out of the workspace.
async fn resolve_in_workspace(
    root: &Path,
    rel: &str,
    writable: &[String],
) -> Result<PathBuf, String> {
    let refused = || format!("Path '{rel}' leaves the workspace or the folders granted to it.");
    if !is_safe_relative_path(rel) {
        return Err(refused());
    }
    let rel_path = Path::new(rel.trim());
    let first = rel_path.components().find_map(|c| match c {
        Component::Normal(name) => Some(name),
        Component::CurDir | Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
            None
        }
    });
    if first.is_some_and(|name| name == WORKSPACE_DIR_NAME) {
        return Err(refused());
    }
    if !writable.is_empty()
        && !writable
            .iter()
            .any(|w| is_safe_relative_path(w) && rel_path.starts_with(w.trim()))
    {
        return Err(refused());
    }
    let root = tokio::fs::canonicalize(root)
        .await
        .map_err(|err| format!("Workspace is unavailable: {err}"))?;
    let target = root.join(rel_path);
    // The deepest entry that exists (a dangling symlink counts) must resolve inside the root.
    let mut probe = target.as_path();
    loop {
        if tokio::fs::symlink_metadata(probe).await.is_ok() {
            let real = tokio::fs::canonicalize(probe)
                .await
                .map_err(|_| refused())?;
            return if real.starts_with(&root) {
                Ok(target)
            } else {
                Err(refused())
            };
        }
        probe = probe.parent().ok_or_else(refused)?;
    }
}

async fn save_artifact(store: &WorkspaceStore, ctx: &ToolContext, args: Value) -> ToolReply {
    let args: SaveArtifactToolArgs = match serde_json::from_value(args) {
        Ok(args) => args,
        Err(err) => return ToolReply::refused(format!("Invalid save_artifact arguments: {err}")),
    };
    let target =
        match resolve_in_workspace(&ctx.workspace_root, &args.path, &ctx.grants.writable_paths)
            .await
        {
            Ok(target) => target,
            Err(reason) => return ToolReply::refused(reason),
        };
    if let Some(parent) = target.parent()
        && let Err(err) = tokio::fs::create_dir_all(parent).await
    {
        return ToolReply::refused(format!("Could not create the folder: {err}"));
    }
    if let Err(err) = tokio::fs::write(&target, args.text.as_bytes()).await {
        return ToolReply::refused(format!("Could not write the file: {err}"));
    }
    let hash = Blake3Hash::new(blake3::hash(args.text.as_bytes()).to_hex().to_string());
    if let (Some(session_id), Some(turn_id)) = (&ctx.session_id, &ctx.turn_id) {
        let record = ArtifactRecord {
            id: format!("art_{}", uuid::Uuid::new_v4().simple()),
            session_id: session_id.clone(),
            turn_id: turn_id.clone(),
            card_id: None,
            chat_id: None,
            invocation_id: Some(ctx.invocation_id.clone()),
            producer: ctx.node_id.as_str().to_owned(),
            iteration: 0,
            name: target
                .file_name()
                .map_or_else(|| args.path.clone(), |n| n.to_string_lossy().into_owned()),
            relative_path: args.path.trim().to_owned(),
            artifact_type: args.artifact_type.unwrap_or(ArtifactType::Document),
            mime: "text/plain".to_owned(),
            blake3_hash: hash.clone(),
            size_bytes: 0,
            created_at_utc_ms: now_utc_ms(),
        };
        if let Err(err) = store
            .db()
            .store_text_with_64k_offload(&store.paths().assets, record, &args.text)
            .await
        {
            return ToolReply::refused(format!("The file was written but not recorded: {err}"));
        }
    }
    ToolReply::ok(&AgentToolResult::ArtifactSaved { hash })
}

async fn get_artifact(ctx: &ToolContext, args: Value) -> ToolReply {
    let args: GetArtifactToolArgs = match serde_json::from_value(args) {
        Ok(args) => args,
        Err(err) => return ToolReply::refused(format!("Invalid get_artifact arguments: {err}")),
    };
    let target = match resolve_in_workspace(&ctx.workspace_root, &args.path, &[]).await {
        Ok(target) => target,
        Err(reason) => return ToolReply::refused(reason),
    };
    match tokio::fs::read_to_string(&target).await {
        Ok(text) => ToolReply::ok(&AgentToolResult::Artifact {
            name: args.path.trim().to_owned(),
            mime: "text/plain".to_owned(),
            text,
        }),
        Err(err) => ToolReply::refused(format!("Could not read '{}': {err}", args.path)),
    }
}

fn tool_to_str(tool: AgentToolName) -> String {
    match serde_json::to_value(tool) {
        Ok(Value::String(s)) => s,
        Ok(_) | Err(_) => String::new(),
    }
}

impl WorkspaceDb {
    /// Logs one tool call as the next `seq` of its invocation. A result above 64 KB keeps a
    /// UTF-8-safe prefix in the row and its full bytes in the CAS at `assets_dir`.
    #[allow(clippy::too_many_arguments)]
    pub async fn insert_tool_call(
        &self,
        assets_dir: &Path,
        ctx: &ToolContext,
        tool: AgentToolName,
        args_json: &str,
        result_text: &str,
        is_error: bool,
        started_at_utc_ms: i64,
        duration_ms: u64,
    ) -> Result<(), DaemonError> {
        let blob_hash = if result_text.len() > ARTIFACT_DB_MAX_BYTES {
            let handle = FsAssetStore::new(assets_dir)
                .put_bytes(
                    result_text.as_bytes(),
                    "tool-result.json",
                    AssetKind::Text,
                    "application/json",
                    &ctx.node_id,
                )
                .await
                .map_err(DaemonError::Contract)?;
            Some(handle.hash)
        } else {
            None
        };
        sqlx::query(
            "INSERT INTO tool_calls (id, invocation_id, seq, tool, args_json, result_preview,
                result_blob_hash, is_error, started_at_utc_ms, duration_ms)
             VALUES (?1, ?2,
                (SELECT COALESCE(MAX(seq), 0) + 1 FROM tool_calls WHERE invocation_id = ?2),
                ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )
        .bind(format!("tc_{}", uuid::Uuid::new_v4().simple()))
        .bind(&ctx.invocation_id)
        .bind(tool_to_str(tool))
        .bind(args_json)
        .bind(truncate_for_db_utf8(result_text))
        .bind(blob_hash.as_ref().map(Blake3Hash::as_str))
        .bind(i64::from(is_error))
        .bind(started_at_utc_ms)
        .bind(i64::try_from(duration_ms).unwrap_or(i64::MAX))
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// The logged tool calls of one invocation, in call order.
    pub async fn list_tool_calls(
        &self,
        invocation_id: &str,
    ) -> Result<Vec<ToolCallRecord>, DaemonError> {
        let rows = sqlx::query(
            "SELECT id, invocation_id, seq, tool, args_json, result_preview, result_blob_hash,
                is_error, started_at_utc_ms, duration_ms
             FROM tool_calls WHERE invocation_id = ?1 ORDER BY seq ASC",
        )
        .bind(invocation_id)
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|row| {
                let tool: String = row.try_get("tool")?;
                let seq: i64 = row.try_get("seq")?;
                let is_error: i64 = row.try_get("is_error")?;
                let duration_ms: i64 = row.try_get("duration_ms")?;
                Ok(ToolCallRecord {
                    id: row.try_get("id")?,
                    invocation_id: row.try_get("invocation_id")?,
                    seq: u32::try_from(seq).unwrap_or(0),
                    tool: serde_json::from_value(Value::String(tool))
                        .map_err(|err| DaemonError::Database(format!("bad tool name: {err}")))?,
                    args_json: row.try_get("args_json")?,
                    result_preview: row.try_get("result_preview")?,
                    result_blob_hash: row
                        .try_get::<Option<String>, _>("result_blob_hash")?
                        .map(Blake3Hash::new),
                    is_error: is_error != 0,
                    started_at_utc_ms: row.try_get("started_at_utc_ms")?,
                    duration_ms: u64::try_from(duration_ms).unwrap_or(0),
                })
            })
            .collect()
    }
}
