#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The consultation service behind `ask_agent`: one read-only consult invocation of a peer per
//! question, along the talk lines of the asker's step. A question takes one message of its
//! conversation's budget atomically when it is accepted and gives it back when it gets no answer
//! because of a failure or a cancel. At most [`MAX_CONCURRENT_CONSULTS`] consults run at once per
//! session; consults never hold a lock while they run, so two agents may consult each other.

use std::{
    collections::{BTreeMap, HashMap},
    num::NonZeroU32,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use flow_contracts::{
    AgentInvocation, AgentMessageKind, AgentMessageRecord, AskAgentToolArgs, ComposedPromptBundle,
    ConversationMode, ConversationRecord, EventStore, LimitKind, NewEvent, NodeId, RunId,
    ToolGrantSet,
    harness::AdapterErrorClass as Class,
    now_utc_ms,
    session_runtime::{InvocationKind, InvocationPlan, SessionEvent},
};
use flow_engine::consultations::{
    ConsultRefusal, ConsultRequest, ResolvedTalkLine, check_consultation_guards,
};
use tokio_util::sync::CancellationToken;

use crate::{
    InvocationRequest, InvocationRunner, ToolContext, WorkspaceStore, agent_executor::PlannedNode,
};

/// Consults that may run at the same time in one session (or run, without a session).
pub const MAX_CONCURRENT_CONSULTS: u32 = 4;
/// The longest a consult may run, whatever the peer's own time budget.
pub const CONSULT_TIMEOUT_SECS: u32 = 300;
/// What the asker reads when its question was cancelled.
pub const CANCELLED_MESSAGE: &str = "The question was cancelled before an answer.";

/// What one work invocation may consult: registered by whoever starts it, for as long as it runs.
pub struct ConsultScope {
    /// The agents asking, outermost first; the last one is the invocation's own node.
    pub chain: Vec<NodeId>,
    /// The talk lines its node may use in its step.
    pub lines: Vec<ResolvedTalkLine>,
    /// The agent's `max_consults`.
    pub max_consults: Option<u32>,
    /// The agent and system prompt of each node it may consult.
    pub peers: BTreeMap<NodeId, PlannedNode>,
    pub runner: InvocationRunner,
    /// The asker's cancel: it cancels its consults too.
    pub cancel: CancellationToken,
}

#[derive(Default)]
struct State {
    /// By invocation id: its scope and the consults it started.
    scopes: HashMap<String, (Arc<ConsultScope>, u32)>,
    /// Running consults by session (or run) key.
    active: HashMap<String, u32>,
}

/// In-memory scopes and concurrency slots; budgets and transcripts live in the workspace store.
#[derive(Clone, Default)]
pub struct ConsultationService {
    state: Arc<Mutex<State>>,
}

/// Keeps a scope registered until dropped.
pub struct ScopeGuard {
    service: ConsultationService,
    invocation_id: String,
}

impl Drop for ScopeGuard {
    fn drop(&mut self) {
        self.service.lock().scopes.remove(&self.invocation_id);
    }
}

/// One of the session's concurrent consult slots, given back when dropped.
struct Slot {
    service: ConsultationService,
    key: String,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut state = self.service.lock();
        if let Some(n) = state.active.get_mut(&self.key) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                state.active.remove(&self.key);
            }
        }
    }
}

/// A peer's answer, with the `conv_…` thread to follow up on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsultAnswer {
    pub text: String,
    pub thread_id: String,
}

/// The conversation of one talk line in one step of a run: every round shares its budget.
#[must_use]
pub fn conversation_id(run_id: &RunId, line: &ResolvedTalkLine) -> String {
    let step = line.step_id.as_ref().map_or("", |s| s.as_str());
    let key = format!("{run_id}\n{}\n{step}", line.line_id);
    format!("talk_{}", &blake3::hash(key.as_bytes()).to_hex()[..24])
}

/// Why a consult got no answer, and whether its message goes back to the budget.
type Unanswered = (bool, String);

fn internal(err: impl std::fmt::Display) -> String {
    format!("The consultation could not be recorded: {err}")
}

impl ConsultationService {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lets the invocation `invocation_id` consult within `scope` until the guard is dropped.
    #[must_use]
    pub fn register(&self, invocation_id: &str, scope: ConsultScope) -> ScopeGuard {
        let entry = (Arc::new(scope), 0);
        self.lock().scopes.insert(invocation_id.to_owned(), entry);
        ScopeGuard {
            service: self.clone(),
            invocation_id: invocation_id.to_owned(),
        }
    }

    fn take_slot(&self, key: &str) -> Option<Slot> {
        let mut state = self.lock();
        let active = state.active.entry(key.to_owned()).or_insert(0);
        if *active >= MAX_CONCURRENT_CONSULTS {
            return None;
        }
        *active += 1;
        Some(Slot {
            service: self.clone(),
            key: key.to_owned(),
        })
    }

    fn count_consult(&self, invocation_id: &str, started: bool) {
        if let Some((_, n)) = self.lock().scopes.get_mut(invocation_id) {
            *n = if started {
                n.saturating_add(1)
            } else {
                n.saturating_sub(1)
            };
        }
    }

    /// Answers one `ask_agent` call of the invocation `ctx` stands for.
    ///
    /// # Errors
    /// The reason the asker reads when the question was refused or got no answer.
    pub async fn ask(
        &self,
        store: &WorkspaceStore,
        ctx: &ToolContext,
        args: AskAgentToolArgs,
    ) -> Result<ConsultAnswer, String> {
        let registered = self.lock().scopes.get(&ctx.invocation_id).cloned();
        let Some((scope, started)) = registered else {
            return Err("No one can be consulted in this step.".to_owned());
        };
        let key = ctx
            .session_id
            .as_ref()
            .map_or_else(|| ctx.run_id.to_string(), |s| s.0.clone());
        let Some(_slot) = self.take_slot(&key) else {
            return Err(format!(
                "{MAX_CONCURRENT_CONSULTS} consultations are already running in this session: \
                 decide on your own or ask again later."
            ));
        };
        let wanted = args.agent_id.as_str();
        let target = scope
            .peers
            .iter()
            .find(|(id, p)| id.as_str() == wanted || p.snapshot.agent_id.as_str() == wanted)
            .map_or_else(|| NodeId::new(wanted), |(id, _)| id.clone());
        let line = scope.lines.iter().find(|l| l.peer == target);
        let mut used = BTreeMap::new();
        if let Some(line) = line {
            let id = conversation_id(&ctx.run_id, line);
            let n = store.db().conversation_used(&id).await.map_err(internal)?;
            used.insert(line.line_id.clone(), n);
        }
        let permit = check_consultation_guards(&ConsultRequest {
            chain: &scope.chain,
            target: &target,
            lines: &scope.lines,
            used_messages: &used,
            consults_started: started,
            max_consults: scope.max_consults,
        })
        .map_err(|refusal| refusal.message())?;
        let (Some(line), Some(peer)) = (line, scope.peers.get(&target)) else {
            return Err(format!("{target} has no agent to consult."));
        };
        let conversation = ConversationRecord {
            id: conversation_id(&ctx.run_id, line),
            run_id: ctx.run_id.clone(),
            session_id: ctx.session_id.clone(),
            talk_line_id: permit.line_id,
            step_id: permit.step_id,
            from_node: ctx.node_id.clone(),
            to_node: target.clone(),
            max_messages: line.max_messages,
            used: 0,
            created_at_utc_ms: now_utc_ms(),
        };
        let reserved = store.db().reserve_message(&conversation).await;
        let Some(used_now) = reserved.map_err(internal)? else {
            return Err(ConsultRefusal::LimitReached { peer: target }.message());
        };
        self.count_consult(&ctx.invocation_id, true);
        let last = used_now >= line.max_messages;
        match consult(store, ctx, &scope, peer, &conversation, &args, last).await {
            Ok(answer) => Ok(answer),
            Err((refund, reason)) => {
                if refund {
                    self.count_consult(&ctx.invocation_id, false);
                    let refunded = store.db().refund_message(&conversation.id).await;
                    refunded.map_err(internal)?;
                }
                Err(reason)
            }
        }
    }
}

fn agent_message(
    conversation: &ConversationRecord,
    thread_id: &str,
    (sender, recipient): (&NodeId, &NodeId),
    kind: AgentMessageKind,
    content: &str,
    invocation_id: &str,
) -> AgentMessageRecord {
    AgentMessageRecord {
        id: format!("msg_{}", uuid::Uuid::new_v4().simple()),
        conversation_id: conversation.id.clone(),
        thread_id: thread_id.to_owned(),
        sender: sender.clone(),
        recipient: recipient.clone(),
        kind,
        content: content.to_owned(),
        invocation_id: Some(invocation_id.to_owned()),
        created_at_utc_ms: now_utc_ms(),
    }
}

/// Runs the consult invocation of `peer` for one accepted question and records its messages.
async fn consult(
    store: &WorkspaceStore,
    ctx: &ToolContext,
    scope: &ConsultScope,
    peer: &PlannedNode,
    conversation: &ConversationRecord,
    args: &AskAgentToolArgs,
    last: bool,
) -> Result<ConsultAnswer, Unanswered> {
    let db = store.db();
    let fail = |err: crate::DaemonError| (true, internal(err));
    let (asker, target) = (&conversation.from_node, &conversation.to_node);
    // A follow-up resumes the thread's consult session; a new thread starts a fresh one.
    let mut follow_up = None;
    if let Some(thread) = &args.conversation_id {
        let found = db.thread_session(&conversation.id, thread).await;
        follow_up = found
            .map_err(fail)?
            .map(|session| (thread.clone(), session));
    }
    let (thread_id, resume) = follow_up.unwrap_or_else(|| {
        let thread = format!("conv_{}", uuid::Uuid::new_v4().simple());
        (thread, None)
    });
    let question = agent_message(
        conversation,
        &thread_id,
        (asker, target),
        AgentMessageKind::Question,
        &args.question,
        &ctx.invocation_id,
    );
    db.insert_agent_message(&question).await.map_err(fail)?;

    let snapshot = &peer.snapshot;
    let caps = (scope.runner.harnesses.get(&snapshot.provider))
        .map(|backend| backend.harness_capabilities())
        .unwrap_or_default();
    let fork_from = match &resume {
        Some(_) => None,
        None => db
            .latest_work_session(&ctx.run_id, target)
            .await
            .map_err(fail)?,
    };
    let (conversation_mode, session, fork) = match (resume, fork_from) {
        (Some(id), _) if caps.resume || caps.session_resume => (
            ConversationMode::Resume {
                conversation_id: id.clone(),
            },
            Some(id),
            None,
        ),
        (_, Some(id)) if caps.fork || caps.session_fork => (
            ConversationMode::Fork {
                conversation_id: id.clone(),
            },
            Some(id),
            Some(true),
        ),
        (Some(_) | None, Some(_) | None) => (ConversationMode::Fresh, None, None),
    };
    let final_note = if last {
        " This is the last message of this conversation: give a final answer."
    } else {
        ""
    };
    let prompt = format!(
        "{asker} consults you while it works. Answer from what you know and can read; change \
         nothing.{final_note}\n\nQuestion: {}",
        args.question
    );
    let invocation_id = format!("inv_{}", uuid::Uuid::new_v4().simple());
    let paths = store.paths();
    let scratch_dir = (paths.run_scratch_dir(&ctx.run_id, target))
        .unwrap_or_else(|| paths.runs.clone())
        .join(&invocation_id);
    tokio::fs::create_dir_all(&scratch_dir)
        .await
        .map_err(|err| (true, internal(err)))?;
    let mut budgets = snapshot.budgets.clone();
    let cap = NonZeroU32::new(CONSULT_TIMEOUT_SECS).unwrap_or(NonZeroU32::MIN);
    budgets.timeout_secs = budgets.timeout_secs.min(cap);
    let plan = InvocationPlan {
        invocation_id: invocation_id.clone(),
        kind: InvocationKind::Consult,
        run_id: ctx.run_id.clone(),
        node_id: target.clone(),
        agent_id: snapshot.agent_id.clone(),
        iteration: 1,
        session_id: ctx.session_id.clone(),
        turn_id: ctx.turn_id.clone(),
        card_id: None,
        parent_invocation_id: Some(ctx.invocation_id.clone()),
        conversation_id: Some(conversation.id.clone()),
        agent_snapshot: snapshot.clone(),
        // The peer's system prompt only: a consult answers a question, not its main task.
        prompt: ComposedPromptBundle {
            system_parts: peer.prompt.system_parts.clone(),
            main_parts: Vec::new(),
        },
        invocation: AgentInvocation {
            model: Some(snapshot.model.clone()).filter(|m| !m.is_empty()),
            effort: snapshot.effort.clone(),
            system_prompt: snapshot.system_prompt.clone(),
            prompt,
            conversation: conversation_mode,
            // The runner keeps only reading and the web for a consult.
            permissions: snapshot.tools.clone(),
            working_dir: ctx.workspace_root.clone(),
            extra_dirs: Vec::new(),
            mcp_servers: Vec::new(),
            scratch_dir,
            resume_session_id: session,
            fork_session: fork,
            stdin_prompt: None,
            workspace_root: Some(ctx.workspace_root.clone()),
        },
        budgets,
        // No run tools: no MCP server, so no sub-agents either.
        grants: ToolGrantSet::default(),
        expected_output: None,
        start_ref: None,
    };
    let request = InvocationRequest {
        plan,
        owned_paths: None,
        check_command: None,
        publish_node_events: true,
        cancel: scope.cancel.child_token(),
    };
    let result = scope.runner.run(store, request).await;
    match result.error_class {
        None => {}
        Some(Class::Cancelled) => return Err((true, CANCELLED_MESSAGE.to_owned())),
        Some(Class::Timeout) => {
            let msg = format!("{target} did not answer in time: decide on your own.");
            return Err((false, msg));
        }
        Some(class) => {
            let detail = result.error_message.unwrap_or_else(|| format!("{class:?}"));
            return Err((true, format!("{target} could not answer: {detail}")));
        }
    }
    let text = result.final_text.unwrap_or_default();
    let answer = agent_message(
        conversation,
        &thread_id,
        (target, asker),
        AgentMessageKind::Answer,
        &text,
        &invocation_id,
    );
    // The answer was given: from here on the message is spent even if recording fails.
    let keep = |err: crate::DaemonError| (false, internal(err));
    db.insert_agent_message(&answer).await.map_err(keep)?;
    if let (true, Some(session_id)) = (last, &ctx.session_id) {
        let event = SessionEvent::LimitReached {
            kind: LimitKind::Conversation,
            detail: format!(
                "The conversation between {asker} and {target} used all its {} messages.",
                conversation.max_messages
            ),
            turn_id: ctx.turn_id.clone(),
        };
        let new = NewEvent::session(session_id.clone(), Some(ctx.run_id.clone()), event);
        let stored = db.event_store().append(new).await;
        stored.map_err(|err| (false, internal(err)))?;
    }
    Ok(ConsultAnswer { text, thread_id })
}
