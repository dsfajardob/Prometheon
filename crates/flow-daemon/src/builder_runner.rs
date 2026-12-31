//! Ephemeral CLI orchestrator runner for Builder turns (HC2, HC8).

use std::{collections::*, path::PathBuf, sync::Arc, time::Duration};

use flow_contracts::{traits::ToolAccess, *};
use flow_engine::mask_secrets;
use serde_json::{Value, json};
use tokio::sync::{RwLock, broadcast, mpsc};

use crate::{
    builder_mcp::*,
    db::now_unix_ms,
    emergency_stop::LooseCli,
    env_policy::{EnvFor, log_billing_names, process_env},
    error::Spec002ApiError,
    event_store::*,
    routes::AppState,
    settings::read_user_settings,
    workspace_stores::WorkspaceStore,
};

#[derive(Clone, Default)]
pub struct BuilderStreamHub(Arc<RwLock<HashMap<BuilderChatId, broadcast::Sender<String>>>>);

impl BuilderStreamHub {
    pub async fn publish(&self, cid: &BuilderChatId, frame: &Value) {
        if let Some(tx) = self.0.read().await.get(cid).cloned()
            && let Ok(s) = serde_json::to_string(frame)
        {
            let _ = tx.send(mask_secrets(&s).into_owned());
        }
    }
    pub async fn subscribe(&self, cid: &BuilderChatId) -> broadcast::Receiver<String> {
        let mut g = self.0.write().await;
        g.entry(cid.clone())
            .or_insert_with(|| broadcast::channel(256).0)
            .subscribe()
    }
    /// Removes the broadcast channel for `cid` when no subscribers remain.
    pub async fn prune_if_idle(&self, cid: &BuilderChatId) {
        let mut g = self.0.write().await;
        if g.get(cid).is_some_and(|tx| tx.receiver_count() == 0) {
            g.remove(cid);
        }
    }
}

struct TicketGuard(BuilderTokenStore, String, bool);
impl Drop for TicketGuard {
    fn drop(&mut self) {
        if !self.2
            && let Ok(h) = tokio::runtime::Handle::try_current()
        {
            let (s, t) = (self.0.clone(), self.1.clone());
            h.spawn(async move {
                let _ = s.revoke_ticket(&t).await;
            });
        }
    }
}
struct ScratchGuard {
    path: Option<PathBuf>,
}
impl ScratchGuard {
    const fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }
    async fn cleanup(mut self) {
        if let Some(path) = self.path.take() {
            let _ = tokio::fs::remove_dir_all(path).await;
        }
    }
}
impl Drop for ScratchGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                drop(handle.spawn_blocking(move || {
                    let _ = std::fs::remove_dir_all(path);
                }));
            } else {
                let _ = std::fs::remove_dir_all(path);
            }
        }
    }
}

/// Hard per-line memory bound for Builder NDJSON stream framing (4 MiB).
const MAX_BUILDER_LINE_BYTES: usize = 4 * 1024 * 1024;
/// Cadence for flushing coalesced Builder `NodeLogChunk` stdout text deltas to SQLite.
const BUILDER_LOG_COALESCE_INTERVAL: Duration = Duration::from_millis(75);
/// Byte threshold triggering an immediate SQLite flush of buffered Builder stdout deltas.
const BUILDER_LOG_COALESCE_BYTES: usize = 4 * 1024;

/// O(N) bounded line scanner that never rescans buffered prefixes and caps memory per line at
/// [`MAX_BUILDER_LINE_BYTES`].
#[derive(Default)]
struct BoundedLineBuf {
    buf: Vec<u8>,
    discarding: bool,
}

impl BoundedLineBuf {
    fn push(&mut self, mut chunk: &[u8], lines: &mut Vec<String>) {
        while !chunk.is_empty() {
            if self.discarding {
                if let Some(nl) = chunk.iter().position(|&b| b == b'\n') {
                    self.discarding = false;
                    chunk = &chunk[nl + 1..];
                } else {
                    return;
                }
                continue;
            }
            let remaining_cap = MAX_BUILDER_LINE_BYTES.saturating_sub(self.buf.len());
            if let Some(nl) = chunk.iter().position(|&b| b == b'\n') {
                if nl <= remaining_cap {
                    if self.buf.is_empty() {
                        lines.push(String::from_utf8_lossy(&chunk[..nl]).into_owned());
                    } else {
                        self.buf.extend_from_slice(&chunk[..nl]);
                        lines.push(String::from_utf8_lossy(&self.buf).into_owned());
                        self.buf.clear();
                    }
                } else {
                    self.buf.extend_from_slice(&chunk[..remaining_cap]);
                    lines.push(String::from_utf8_lossy(&self.buf).into_owned());
                    self.buf.clear();
                }
                chunk = &chunk[nl + 1..];
            } else if chunk.len() > remaining_cap {
                self.buf.extend_from_slice(&chunk[..remaining_cap]);
                lines.push(String::from_utf8_lossy(&self.buf).into_owned());
                self.buf.clear();
                self.discarding = true;
                return;
            } else {
                self.buf.extend_from_slice(chunk);
                return;
            }
        }
    }

    fn finish(&mut self) -> Option<String> {
        self.discarding = false;
        if self.buf.is_empty() {
            return None;
        }
        let line = String::from_utf8_lossy(&self.buf).into_owned();
        self.buf.clear();
        Some(line)
    }
}

#[derive(Default)]
struct BuilderLogCoalescer {
    stdout_buf: String,
}

impl BuilderLogCoalescer {
    fn is_empty(&self) -> bool {
        self.stdout_buf.is_empty()
    }

    async fn push_stdout(&mut self, es: &WorkspaceEventStore, rid: &RunId, text: &str) {
        if text.is_empty() {
            return;
        }
        self.stdout_buf.push_str(text);
        if self.stdout_buf.len() >= BUILDER_LOG_COALESCE_BYTES {
            self.flush(es, rid).await;
        }
    }

    async fn flush(&mut self, es: &WorkspaceEventStore, rid: &RunId) {
        if self.stdout_buf.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.stdout_buf);
        emit_log(es, rid, LogStream::Stdout, text).await;
    }
}

pub(crate) struct TurnOut {
    pub content: String,
    pub tools: Vec<BuilderToolCallSummary>,
    pub tokens: Option<TokenUsage>,
    pub conv_id: Option<String>,
}
#[derive(Default)]
struct Acc {
    text: String,
    res: String,
    tools: Vec<BuilderToolCallSummary>,
    tok: Option<TokenUsage>,
    conv: Option<String>,
    err: Option<String>,
}

pub(crate) fn err422(f: &str, c: &str, m: impl Into<String>) -> Spec002ApiError {
    let msg = m.into();
    Spec002ApiError::unprocessable(
        msg.clone(),
        vec![FieldValidationError {
            field: f.into(),
            code: c.into(),
            message: msg,
        }],
    )
}

/// The CLI a Builder turn runs on: from the agent picked for the chat or from the default CLI.
pub(crate) struct BuilderCli {
    pub harness_id: HarnessId,
    pub model: Option<String>,
    pub effort: Option<EffortId>,
    pub system_prompt: String,
}

impl BuilderCli {
    pub(crate) fn from_agent(agent: &AgentProfile) -> Result<Self, Spec002ApiError> {
        let AgentRuntimeConfig::CliHarness {
            provider,
            model,
            effort,
            system_prompt,
            ..
        } = &agent.runtime
        else {
            return Err(err422(
                "orchestrator_agent_id",
                "unsupported_agent_kind",
                "Builder orchestrator must be a CLI harness agent",
            ));
        };
        Ok(Self {
            harness_id: provider.clone(),
            model: (!model.trim().is_empty()).then(|| model.clone()),
            effort: effort.clone(),
            system_prompt: system_prompt.clone(),
        })
    }
}

pub(crate) fn resolve_mcp_backend(
    st: &AppState,
    cli: &BuilderCli,
) -> Result<Arc<dyn CliHarnessBackend>, Spec002ApiError> {
    let provider = &cli.harness_id;
    let b = st.harness_registry.get(provider).ok_or_else(|| {
        err422(
            "orchestrator_agent_id",
            "unknown_harness",
            format!("Unknown harness '{provider}'"),
        )
    })?;
    if !b.harness_capabilities().mcp {
        return Err(err422(
            "orchestrator_agent_id",
            "mcp_unsupported",
            format!("Harness '{}' does not support MCP", b.display_name()),
        ));
    }
    Ok(b)
}

async fn emit_log(es: &WorkspaceEventStore, rid: &RunId, stream: LogStream, text: String) {
    let nid = NodeId::from("builder_orchestrator");
    let ev = RunEvent::NodeLogChunk {
        run_id: rid.clone(),
        node_id: nid,
        stream,
        text: mask_secrets(&text).into_owned(),
        timestamp_unix_ms: now_unix_ms(),
    };
    let _ = es.append(NewEvent::run(rid.clone(), None, ev)).await;
}

struct StreamSink<'a> {
    st: &'a BuilderStreamHub,
    es: &'a WorkspaceEventStore,
    cid: &'a BuilderChatId,
    rid: &'a RunId,
}

async fn fold_line(
    line: &str,
    src: StreamSource,
    b: &dyn CliHarnessBackend,
    acc: &mut Acc,
    sink: &StreamSink<'_>,
    coalescer: &mut BuilderLogCoalescer,
) {
    let (st, es, cid, rid) = (sink.st, sink.es, sink.cid, sink.rid);
    for ev in b.parse_stream_line(line.strip_suffix('\r').unwrap_or(line), src) {
        match ev {
            HarnessStreamEvent::Text { text } => {
                if !acc.text.is_empty() {
                    acc.text.push('\n');
                }
                acc.text.push_str(&text);
                st.publish(cid, &json!({ "type": "text_delta", "delta": text }))
                    .await;
                coalescer.push_stdout(es, rid, &text).await;
            }
            HarnessStreamEvent::TextDelta { text } => {
                acc.text.push_str(&text);
                st.publish(cid, &json!({ "type": "text_delta", "delta": text }))
                    .await;
                coalescer.push_stdout(es, rid, &text).await;
            }
            HarnessStreamEvent::ToolResult {
                name, ok, summary, ..
            } => {
                coalescer.flush(es, rid).await;
                let item = BuilderToolCallSummary {
                    tool_name: name,
                    summary,
                    succeeded: ok,
                };
                st.publish(cid, &json!({ "type": "tool_summary", "summary": item }))
                    .await;
                emit_log(
                    es,
                    rid,
                    LogStream::System,
                    format!("[tool:{}] {}", item.tool_name, item.summary),
                )
                .await;
                acc.tools.push(item);
            }
            HarnessStreamEvent::Usage { usage, scope, .. } => {
                coalescer.flush(es, rid).await;
                let tot = match (acc.tok.as_ref(), scope) {
                    (Some(p), UsageScope::Delta) => p.saturating_add(&usage),
                    _ => usage,
                };
                acc.tok = Some(tot);
                st.publish(cid, &json!({ "type": "token_usage", "token_usage": tot }))
                    .await;
                let ev = RunEvent::NodeTelemetry {
                    run_id: rid.clone(),
                    node_id: NodeId::from("builder_orchestrator"),
                    iteration: 1,
                    token_usage: tot,
                    run_tokens: tot,
                    quota_status: QuotaStatus::Healthy,
                };
                let _ = es.append(NewEvent::run(rid.clone(), None, ev)).await;
            }
            HarnessStreamEvent::Conversation { conversation_id } => {
                acc.conv = Some(conversation_id);
            }
            HarnessStreamEvent::SessionStarted { session_id, .. } if acc.conv.is_none() => {
                acc.conv = Some(session_id);
            }
            HarnessStreamEvent::Result { text, .. } | HarnessStreamEvent::Final { text, .. }
                if acc.res.is_empty() && !text.is_empty() =>
            {
                acc.res = text;
            }
            HarnessStreamEvent::Error { message } => acc.err = Some(message),
            HarnessStreamEvent::Result { .. }
            | HarnessStreamEvent::Final { .. }
            | HarnessStreamEvent::SessionStarted { .. }
            | HarnessStreamEvent::Reasoning { .. }
            | HarnessStreamEvent::ReasoningDelta { .. }
            | HarnessStreamEvent::MessageEnded
            | HarnessStreamEvent::ToolCall { .. }
            | HarnessStreamEvent::LogLine { .. }
            | HarnessStreamEvent::Asset { .. }
            | HarnessStreamEvent::Quota { .. }
            | HarnessStreamEvent::PlanWindow { .. }
            | HarnessStreamEvent::LimitHit { .. }
            | HarnessStreamEvent::Unknown { .. }
            | HarnessStreamEvent::UnknownEvent { .. } => {}
        }
    }
}

async fn consume(
    mut rx: mpsc::Receiver<RawLogChunk>,
    b: Arc<dyn CliHarnessBackend>,
    st: BuilderStreamHub,
    es: Arc<WorkspaceEventStore>,
    cid: BuilderChatId,
    rid: RunId,
) -> Acc {
    let mut acc = Acc::default();
    let (mut ob, mut eb) = (BoundedLineBuf::default(), BoundedLineBuf::default());
    let mut coalescer = BuilderLogCoalescer::default();
    let mut lines = Vec::new();
    let mut flush_tick = tokio::time::interval(BUILDER_LOG_COALESCE_INTERVAL);
    flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let sink = StreamSink {
        st: &st,
        es: &es,
        cid: &cid,
        rid: &rid,
    };
    loop {
        tokio::select! {
            chunk = rx.recv() => {
                let Some(c) = chunk else {
                    break;
                };
                let (buf, src) = if c.stream == LogStream::Stdout {
                    (&mut ob, StreamSource::Stdout)
                } else {
                    (&mut eb, StreamSource::Stderr)
                };
                lines.clear();
                buf.push(&c.bytes, &mut lines);
                for line in &lines {
                    fold_line(line, src, b.as_ref(), &mut acc, &sink, &mut coalescer).await;
                }
            }
            _ = flush_tick.tick(), if !coalescer.is_empty() => {
                coalescer.flush(&es, &rid).await;
            }
        }
    }
    for (buf, src) in [
        (&mut ob, StreamSource::Stdout),
        (&mut eb, StreamSource::Stderr),
    ] {
        if let Some(line) = buf.finish() {
            fold_line(&line, src, b.as_ref(), &mut acc, &sink, &mut coalescer).await;
        }
    }
    coalescer.flush(&es, &rid).await;
    acc
}

/// The person's message of one Builder turn: its text, whether they edited the draft by hand
/// since the previous turn, and the registered cancel handle the emergency stop ends its CLI by.
pub(crate) struct TurnMessage<'a> {
    pub content: &'a str,
    pub edited: bool,
    pub stoppable: &'a LooseCli,
}

/// How a drafted flow runs another flow: the `subflow_nodes` of its file.
fn subflow_nodes_note() -> String {
    format!(
        "A flow step that runs another flow goes in the flow file's `subflow_nodes`: `node_id`, \
         `label`, `flow_id` (a flow of list_flows or of this draft), `output_kind` (what the \
         flow it runs returns), `turn_id` and `position`; `pinned_version` runs one saved \
         version, `given_bindings` hand it values, `enabled: false` skips it. A flow never runs \
         itself, and flows nest at most {MAX_CHILD_DEPTH} levels deep."
    )
}

pub(crate) async fn run_builder_turn(
    st: &AppState,
    store: &Arc<WorkspaceStore>,
    chat: &BuilderChat,
    did: &BuilderDraftId,
    cli: &BuilderCli,
    message: TurnMessage<'_>,
) -> Result<TurnOut, Spec002ApiError> {
    let TurnMessage {
        content: user,
        edited,
        stoppable,
    } = message;
    let backend = resolve_mcp_backend(st, cli)?;
    // The CLI runs from where detection found it, never by its bare name from `PATH`.
    let Some(program) = st.detection_cache.binary(&cli.harness_id).await else {
        let msg = format!(
            "{} is not installed on this computer. Install it, then refresh CLIs in Settings.",
            backend.display_name()
        );
        return Err(Spec002ApiError::unprocessable(msg, Vec::new()));
    };
    // A Builder turn works in a scratch folder of no project: the keys that bill it may pass are
    // the names the person ticked for it in the app's settings.
    let ticks = read_user_settings(&st.data_dir)
        .await?
        .builder_billing_opt_in;
    let root = std::env::temp_dir().join(format!(
        "prometheon-builder-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let (workdir, scratch_dir) = (root.join("work"), root.join("scratch"));
    for d in [&workdir, &scratch_dir] {
        tokio::fs::create_dir_all(d)
            .await
            .map_err(|e| Spec002ApiError::internal(format!("Scratch mkdir: {e}")))?;
    }
    let scratch = ScratchGuard::new(root.clone());
    let tok = st
        .builder_tokens
        .issue_ticket(
            store.paths().workspace_root.clone(),
            chat.id.clone(),
            did.clone(),
            None,
            None,
        )
        .await;
    let mut tg = TicketGuard(st.builder_tokens.clone(), tok.clone(), false);
    let mcp_url = format!("http://{}/api/builder/mcp", st.listen_addr);
    // An id recorded by another CLI is never resumed: that turn starts a new conversation.
    let prior = chat
        .cli_conversation_id
        .as_deref()
        .filter(|_| chat.cli_conversation_harness_id.as_ref() == Some(&cli.harness_id));
    let conversation = select_conversation_mode(backend.as_ref(), prior);
    let mut sys = vec![
        "You are Prometheon Builder. Use only prometheon_builder MCP tools (list_agents, get_agent, list_flows, get_flow, list_templates, list_models, list_library, read_draft, draft_agent, draft_flow, validate_draft).".to_owned(),
        subflow_nodes_note(),
    ];
    if !cli.system_prompt.trim().is_empty() {
        sys.insert(0, cli.system_prompt.trim().to_owned());
    }
    if let Some(f) = &chat.target_flow_id {
        sys.push(format!("Target flow scope: {f}"));
    }
    if let Some(a) = &chat.target_agent_id {
        sys.push(format!("Target agent scope: {a}"));
    }
    let prompt = if edited {
        format!(
            "[System Note: The user edited the draft by hand since the previous turn. Call read_draft first so you work from their latest edits.]\n\n{user}"
        )
    } else {
        user.into()
    };
    let mcp = McpServerSpec {
        name: "prometheon_builder".into(),
        command: "prometheon-builder-mcp".into(),
        args: vec!["--url".into(), mcp_url.clone()],
        env_names: vec![
            "PROMETHEON_BUILDER_MCP_URL".into(),
            "PROMETHEON_BUILDER_TOKEN".into(),
        ],
    };
    let perms = ToolPermissions {
        read: false,
        edit: false,
        shell: false,
        web: false,
        library_item_ids: Vec::new(),
    };
    let mut cmd = backend.build_invocation(&AgentInvocation {
        read_only_dirs: None,
        model: cli.model.clone(),
        effort: cli.effort.clone(),
        system_prompt: sys.join("\n\n"),
        prompt,
        conversation,
        permissions: perms,
        working_dir: workdir.clone(),
        extra_dirs: Vec::new(),
        mcp_servers: vec![mcp],
        scratch_dir: scratch_dir.clone(),
        resume_session_id: None,
        fork_session: None,
        stdin_prompt: None,
        workspace_root: None,
        sub_agents: None,
    });
    cmd.program = program.to_string_lossy().into_owned();
    // Of the user's variables, only what the run environment filter passes: the default rules
    // with the Builder's ticks. The MCP address, chat id and ticket below are set after them.
    let builder = EnvFor {
        scope: EnvScope::Agent,
        agent_id: None,
        keep_names: &[],
        own_names: &[],
        harness: Some(&cli.harness_id),
        only: None,
    };
    let (catalog, registry) = (&st.environment.catalog, st.harness_registry.as_ref());
    let policy = ProjectEnvPolicy {
        billing_opt_in: ticks.unwrap_or_default(),
        ..ProjectEnvPolicy::default()
    };
    let audit = process_env(catalog, Some(registry), &policy, &builder);
    log_billing_names("Builder turn", &cli.harness_id, &audit);
    cmd.env.inherit_only = Some(audit.passed);
    cmd.env
        .set
        .insert("PROMETHEON_BUILDER_MCP_URL".into(), mcp_url);
    cmd.env
        .set
        .insert("PROMETHEON_BUILDER_CHAT_ID".into(), chat.id.as_str().into());
    let (rid, (log_tx, log_rx)) = (RunId::new(chat.id.as_str()), mpsc::channel(128));
    let task = tokio::spawn(consume(
        log_rx,
        backend,
        st.builder_streams.clone(),
        Arc::clone(store.db().event_store()),
        chat.id.clone(),
        rid.clone(),
    ));
    let access = ToolAccess {
        wiring: ToolWiring {
            ticket_var: "PROMETHEON_BUILDER_TOKEN".into(),
            ..ToolWiring::default()
        },
        ticket: RunTicket::new(tok),
    };
    let req = HarnessRequest {
        run_id: rid,
        node_id: NodeId::from("builder_orchestrator"),
        iteration: 1,
        harness_id: Some(cli.harness_id.clone()),
        command_line: cmd,
        output_globs: Vec::new(),
        workdir,
        scratch_dir,
        log_file: root.join("builder.log"),
        inputs: BTreeMap::new(),
        tool_access: Some(access),
    };
    let exec_res = st
        .harness_adapter
        .execute(req, log_tx, stoppable.token())
        .await;
    let mut acc = task.await.unwrap_or_default();
    tg.2 = true;
    let mut tools = st.builder_tokens.revoke_ticket_with_summaries(&tg.1).await;
    scratch.cleanup().await;
    let result = async {
        if stoppable.token().is_cancelled() {
            let msg = "The emergency stop ended this Builder turn.";
            st.builder_streams
                .publish(&chat.id, &json!({ "type": "error", "message": msg }))
                .await;
            return Err(Spec002ApiError::conflict(msg, Vec::new()));
        }
        let out = exec_res
            .map_err(|e| Spec002ApiError::internal(format!("Builder harness failed: {e}")))?;
        if out.exit_code != 0 {
            let raw_msg = acc
                .err
                .unwrap_or_else(|| format!("Builder CLI exited with status {}", out.exit_code));
            let msg = mask_secrets(&raw_msg).into_owned();
            st.builder_streams
                .publish(&chat.id, &json!({ "type": "error", "message": msg }))
                .await;
            return Err(Spec002ApiError::unprocessable(msg, Vec::new()));
        }
        let raw_content = if !acc.text.trim().is_empty() {
            acc.text
        } else if !acc.res.trim().is_empty() {
            st.builder_streams
                .publish(&chat.id, &json!({ "type": "text_delta", "delta": acc.res }))
                .await;
            acc.res
        } else {
            out.stdout_text
        };
        let content = mask_secrets(&raw_content).into_owned();
        tools.append(&mut acc.tools);
        for t in &mut tools {
            t.tool_name = mask_secrets(&t.tool_name).into_owned();
            t.summary = mask_secrets(&t.summary).into_owned();
        }
        let tokens = acc.tok.or_else(|| {
            (out.token_usage.input_tokens > 0 || out.token_usage.output_tokens > 0)
                .then_some(out.token_usage)
        });
        Ok(TurnOut {
            content,
            tools,
            tokens,
            conv_id: acc.conv,
        })
    }
    .await;
    st.builder_streams.prune_if_idle(&chat.id).await;
    result
}

fn select_conversation_mode(
    backend: &dyn CliHarnessBackend,
    conv_id: Option<&str>,
) -> ConversationMode {
    if backend.harness_capabilities().resume {
        conv_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map_or(ConversationMode::Fresh, |cid| ConversationMode::Resume {
                conversation_id: cid.into(),
            })
    } else {
        ConversationMode::Fresh
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct StubResumeBackend {
        resume: bool,
    }

    impl CliHarnessBackend for StubResumeBackend {
        fn harness_id(&self) -> HarnessId {
            HarnessId::new("ClaudeCode")
        }
        fn class_name(&self) -> &'static str {
            "StubResumeBackend"
        }
        fn display_name(&self) -> &'static str {
            "Stub"
        }
        fn binary_name(&self) -> &'static str {
            "stub"
        }
        fn capabilities(&self) -> Vec<String> {
            vec!["mcp".into()]
        }
        fn harness_capabilities(&self) -> HarnessCapabilities {
            HarnessCapabilities {
                mcp: true,
                resume: self.resume,
                ..HarnessCapabilities::default()
            }
        }
        fn build_agent_invocation_args(
            &self,
            _model: &str,
            _effort: Option<EffortId>,
            _system_prompt: &str,
            rendered_main_prompt: &str,
            _capabilities: &[String],
        ) -> Vec<String> {
            vec![rendered_main_prompt.to_owned()]
        }
        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            HarnessCommandLine {
                program: "stub".into(),
                args: vec![invocation.prompt.clone()],
                stdin: None,
                env: EnvChanges::default(),
                scratch_files: Vec::new(),
            }
        }
        fn parse_stream_line(&self, line: &str, _source: StreamSource) -> Vec<HarnessStreamEvent> {
            vec![HarnessStreamEvent::Conversation {
                conversation_id: line.to_owned(),
            }]
        }
    }

    #[test]
    fn the_builder_is_told_how_a_flow_runs_another() {
        let note = subflow_nodes_note();
        for word in [
            "`subflow_nodes`",
            "`flow_id`",
            "`output_kind`",
            "nest at most 3 levels",
        ] {
            assert!(note.contains(word), "{word}: {note}");
        }
    }

    #[test]
    fn selects_resume_mode_only_when_supported_and_prior_id_exists() {
        let resumable = StubResumeBackend { resume: true };
        let non_resumable = StubResumeBackend { resume: false };
        assert_eq!(
            select_conversation_mode(&resumable, Some("conv-42")),
            ConversationMode::Resume {
                conversation_id: "conv-42".into()
            }
        );
        assert_eq!(
            select_conversation_mode(&resumable, Some("   ")),
            ConversationMode::Fresh
        );
        assert_eq!(
            select_conversation_mode(&non_resumable, Some("conv-42")),
            ConversationMode::Fresh
        );
    }

    #[tokio::test]
    async fn fold_line_captures_conversation_id() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::TempDir::new()?;
        let db = crate::WorkspaceDb::connect(&dir.path().join("store.db")).await?;
        let mut acc = Acc::default();
        let hub = BuilderStreamHub::default();
        let cid = BuilderChatId::generate();
        let rid = RunId::new("run_test");
        let sink = StreamSink {
            st: &hub,
            es: db.event_store(),
            cid: &cid,
            rid: &rid,
        };
        let mut coalescer = BuilderLogCoalescer::default();
        fold_line(
            "conv-99",
            StreamSource::Stdout,
            &StubResumeBackend { resume: true },
            &mut acc,
            &sink,
            &mut coalescer,
        )
        .await;
        assert_eq!(acc.conv.as_deref(), Some("conv-99"));
        Ok(())
    }

    #[test]
    fn bounded_line_buf_caps_memory_and_recovers_after_oversized_line() {
        let mut scanner = BoundedLineBuf::default();
        let mut lines = Vec::new();
        let chunk = vec![b'a'; 64 * 1024];
        // Stream 5 MiB without a newline in 64 KiB chunks.
        for _ in 0..80 {
            scanner.push(&chunk, &mut lines);
            assert!(scanner.buf.len() <= MAX_BUILDER_LINE_BYTES);
        }
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].len(), MAX_BUILDER_LINE_BYTES);
        assert!(scanner.discarding);

        // Terminating newline ends discard mode; following normal line parses intact.
        scanner.push(b"ignored-tail\nnext-line\n", &mut lines);
        assert!(!scanner.discarding);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1], "next-line");
        assert!(scanner.finish().is_none());
    }

    #[tokio::test]
    async fn consume_coalesces_rapid_text_deltas_for_sqlite_while_streaming_live()
    -> Result<(), Box<dyn std::error::Error>> {
        struct DeltaBackend;
        impl CliHarnessBackend for DeltaBackend {
            fn harness_id(&self) -> HarnessId {
                HarnessId::new("ClaudeCode")
            }
            fn class_name(&self) -> &'static str {
                "DeltaBackend"
            }
            fn display_name(&self) -> &'static str {
                "Delta"
            }
            fn binary_name(&self) -> &'static str {
                "delta"
            }
            fn capabilities(&self) -> Vec<String> {
                vec!["mcp".into()]
            }
            fn harness_capabilities(&self) -> HarnessCapabilities {
                HarnessCapabilities {
                    mcp: true,
                    ..HarnessCapabilities::default()
                }
            }
            fn build_agent_invocation_args(
                &self,
                _model: &str,
                _effort: Option<EffortId>,
                _system_prompt: &str,
                rendered_main_prompt: &str,
                _capabilities: &[String],
            ) -> Vec<String> {
                vec![rendered_main_prompt.to_owned()]
            }
            fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
                HarnessCommandLine {
                    program: "delta".into(),
                    args: vec![invocation.prompt.clone()],
                    stdin: None,
                    env: EnvChanges::default(),
                    scratch_files: Vec::new(),
                }
            }
            fn parse_stream_line(
                &self,
                line: &str,
                _source: StreamSource,
            ) -> Vec<HarnessStreamEvent> {
                vec![HarnessStreamEvent::TextDelta {
                    text: line.to_owned(),
                }]
            }
        }

        let dir = tempfile::TempDir::new()?;
        let db = crate::WorkspaceDb::connect(&dir.path().join("store.db")).await?;
        let hub = BuilderStreamHub::default();
        let cid = BuilderChatId::generate();
        let rid = RunId::new("run_coalesce_builder");
        let mut live_rx = hub.subscribe(&cid).await;
        let live_seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let live_seen_task = Arc::clone(&live_seen);
        let live_counter = tokio::spawn(async move {
            loop {
                match live_rx.recv().await {
                    Ok(frame) if frame.contains("\"text_delta\"") => {
                        live_seen_task.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });

        let (tx, rx) = mpsc::channel(64);
        let consumer = tokio::spawn(consume(
            rx,
            Arc::new(DeltaBackend),
            hub.clone(),
            Arc::clone(db.event_store()),
            cid.clone(),
            rid.clone(),
        ));
        let mut expected = String::new();
        for i in 0..500_u32 {
            let token = format!("t{i} ");
            expected.push_str(&token);
            tx.send(RawLogChunk {
                node_id: NodeId::from("builder_orchestrator"),
                stream: LogStream::Stdout,
                bytes: format!("{token}\n").into_bytes(),
                timestamp_unix_ms: u64::from(i),
            })
            .await?;
        }
        drop(tx);
        let acc = consumer.await?;
        assert_eq!(acc.text, expected);

        // Live hub streamed frames immediately; channel stays alive while subscribed and prunes
        // once all subscribers drop.
        for _ in 0..50 {
            if live_seen.load(std::sync::atomic::Ordering::SeqCst) > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(live_seen.load(std::sync::atomic::Ordering::SeqCst) > 0);
        hub.prune_if_idle(&cid).await;
        assert!(hub.0.read().await.contains_key(&cid));
        live_counter.abort();
        let _ = live_counter.await;
        hub.prune_if_idle(&cid).await;
        assert!(!hub.0.read().await.contains_key(&cid));

        let stored = db
            .event_store()
            .replay(&EventFilter::default(), 0, 1_000)
            .await?;
        assert!(
            stored.len() <= 20,
            "expected <=20 coalesced SQLite log rows for 500 rapid deltas, got {}",
            stored.len()
        );
        let mut persisted = String::new();
        for ev in stored {
            if let EventPayload::Run(RunEvent::NodeLogChunk { text, .. }) = ev.payload {
                persisted.push_str(&text);
            }
        }
        assert_eq!(persisted, expected);
        Ok(())
    }
}
