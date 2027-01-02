//! The consultation service behind `ask_agent`: one read-only consult invocation of a peer per
//! question, along the talk lines of the asker's step. A question takes one message of its
//! conversation's budget atomically when it is accepted and gives it back when it gets no answer
//! because of a failure or a cancel. At most [`MAX_CONCURRENT_CONSULTS`] consults run at once per
//! session; consults never hold a lock while they run, so two agents may consult each other.
//! A consult runs in its asker's folder, with edit and shell off and the read-only folders set.
//! The peer answers as its node in the flow: its prompt opens with the node's own words (the main
//! prompt the flow node or the session set for it, what the flow tells it to know and say), and
//! the question closes it as the task. The agent's own task template is its work, never told in a
//! consult: its system prompt already carries its role.

use std::{
    collections::{BTreeMap, HashMap},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU32, Ordering},
    },
};

use flow_contracts::{
    AgentId, AgentInvocation, AgentMessageKind as Kind, AgentMessageRecord, AskAgentToolArgs,
    ComposedPromptBundle, ComposedPromptPart, ConversationMode, ConversationRecord, EventStore,
    LimitKind, NewEvent, NodeId, PromptPartOrigin, RunId, ToolPermissions,
    harness::AdapterErrorClass as Class,
    now_utc_ms,
    session_runtime::{InvocationKind, InvocationPlan, SessionEvent},
};
use flow_engine::{
    consultations::{
        ConsultRefusal, ConsultRequest, DEFAULT_MAX_CONSULTS, ResolvedTalkLine,
        check_consultation_guards,
    },
    invocation_rules::effective_tool_grants,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::{
    InvocationRequest, InvocationRunner, ToolContext, WorkspaceStore,
    agent_executor::{PlannedNode, slot_recorded_apart},
};

/// Consults that may run at the same time in one session (or run, without a session).
pub const MAX_CONCURRENT_CONSULTS: usize = 4;
/// The longest a consult may run, whatever the peer's own time budget.
pub const CONSULT_TIMEOUT_SECS: u32 = 300;
pub const CANCELLED_MESSAGE: &str = "The question was cancelled before an answer.";
const LAST_MESSAGE_NOTE: &str = " This is the last message of this conversation: answer finally.";
/// How a consult reads the peer node's own words that open its prompt.
const BY_INSTRUCTIONS: &str = " The text above is your part in this flow: answer as it tells \
     you, from what you know and can read. Its work is not your task now and you change nothing: \
     the question is your task.";

/// What one work invocation may consult: registered by whoever starts it, for as long as it runs.
pub struct ConsultScope {
    /// The agents asking, outermost first; the last one is the invocation's own node.
    pub chain: Vec<NodeId>,
    /// The agent of the invocation's own node, recorded on its conversations.
    pub asker_agent_id: AgentId,
    /// The talk lines its node may use in its step.
    pub lines: Vec<ResolvedTalkLine>,
    pub max_consults: Option<u32>,
    /// The agent and system prompt of each node it may consult.
    pub peers: BTreeMap<NodeId, PlannedNode>,
    /// The asker's working folder: its peers answer from what is there.
    pub working_dir: PathBuf,
    /// The run's read-only folders.
    pub read_only_dirs: Option<Vec<PathBuf>>,
    pub runner: InvocationRunner,
    /// The asker's cancel: it cancels its consults too.
    pub cancel: CancellationToken,
}

#[derive(Default)]
struct State {
    /// By invocation id: its scope and how many consults it started.
    scopes: HashMap<String, (Arc<ConsultScope>, Arc<AtomicU32>)>,
    /// Concurrent consult slots by session (or run).
    slots: HashMap<String, Arc<Semaphore>>,
}

/// In-memory scopes and concurrency slots; budgets and transcripts live in the workspace store.
#[derive(Clone, Default)]
pub struct ConsultationService {
    state: Arc<Mutex<State>>,
}

/// Refusal or failure from `ask_agent`, retaining the peer's invocation id when one ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsultError {
    pub reason: String,
    pub invocation_id: Option<String>,
}

impl From<String> for ConsultError {
    fn from(reason: String) -> Self {
        Self {
            reason,
            invocation_id: None,
        }
    }
}

/// Keeps a scope registered until dropped.
pub struct ScopeGuard(ConsultationService, String);

impl Drop for ScopeGuard {
    fn drop(&mut self) {
        self.0.lock().scopes.remove(&self.1);
    }
}

/// Releases a consultation concurrency permit and prunes the idle `State::slots` entry once no
/// other caller holds a reference to that semaphore and all permits have been returned.
struct SlotGuard {
    service: ConsultationService,
    key: String,
    semaphore: Arc<Semaphore>,
    permit: Option<OwnedSemaphorePermit>,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        // Release the permit first so `OwnedSemaphorePermit` drops its internal `Arc<Semaphore>`
        // and `available_permits()` reflects our return before we inspect strong_count under lock.
        drop(self.permit.take());
        let mut state = self.service.lock();
        if let Some(entry) = state.slots.get(&self.key)
            && Arc::ptr_eq(entry, &self.semaphore)
            && Arc::strong_count(&self.semaphore) == 2
            && self.semaphore.available_permits() == MAX_CONCURRENT_CONSULTS
        {
            state.slots.remove(&self.key);
        }
    }
}

/// Outcome of a failed [`consult`] execution, distinguishing whether the reserved conversation
/// message and per-invocation consult budget should be refunded.
enum ConsultFailure {
    /// The peer did not answer through no fault of its own (setup/launch failure or cancel):
    /// refund the reserved message and consult claim.
    Refundable {
        reason: String,
        invocation_id: Option<String>,
    },
    /// The peer spent its budget (timeout) or already delivered an answer before post-answer
    /// persistence failed: keep the message and consult claim spent.
    Consumed {
        reason: String,
        invocation_id: Option<String>,
    },
}

impl ConsultFailure {
    fn refundable(reason: String, invocation_id: Option<String>) -> Self {
        Self::Refundable {
            reason,
            invocation_id,
        }
    }

    fn consumed(reason: String, invocation_id: Option<String>) -> Self {
        Self::Consumed {
            reason,
            invocation_id,
        }
    }

    fn into_consult_error(self) -> ConsultError {
        match self {
            Self::Refundable {
                reason,
                invocation_id,
            }
            | Self::Consumed {
                reason,
                invocation_id,
            } => ConsultError {
                reason,
                invocation_id,
            },
        }
    }
}

/// The conversation of one talk line in one step of a run: every round shares its budget.
#[must_use]
pub fn conversation_id(run_id: &RunId, line: &ResolvedTalkLine) -> String {
    let step = line.step_id.as_ref().map_or("", |s| s.as_str());
    let key = format!("{run_id}\n{}\n{step}", line.line_id);
    format!("talk_{}", &blake3::hash(key.as_bytes()).to_hex()[..24])
}

fn internal(err: impl std::fmt::Display) -> String {
    format!("The consultation could not be recorded: {err}")
}

impl ConsultationService {
    fn lock(&self) -> MutexGuard<'_, State> {
        crate::lock::lock_mutex(&self.state)
    }

    /// Lets the invocation `invocation_id` consult within `scope` until the guard is dropped.
    #[must_use]
    pub fn register(&self, invocation_id: &str, scope: ConsultScope) -> ScopeGuard {
        let entry = (Arc::new(scope), Arc::default());
        self.lock().scopes.insert(invocation_id.to_owned(), entry);
        ScopeGuard(self.clone(), invocation_id.to_owned())
    }

    /// Acquires one concurrency slot for `key` while holding `state`, inserting a new semaphore
    /// if absent and returning a [`SlotGuard`] that prunes the entry once idle. Keeping permit
    /// acquisition inside `self.state` prevents any acquire-vs-prune race against [`SlotGuard::drop`].
    fn acquire_slot_locked(&self, state: &mut State, key: String) -> Option<SlotGuard> {
        let semaphore = if let Some(existing) = state.slots.get(&key) {
            Arc::clone(existing)
        } else {
            let created = Arc::new(Semaphore::new(MAX_CONCURRENT_CONSULTS));
            state.slots.insert(key.clone(), Arc::clone(&created));
            created
        };
        let permit = Arc::clone(&semaphore).try_acquire_owned().ok()?;
        Some(SlotGuard {
            service: self.clone(),
            key,
            semaphore,
            permit: Some(permit),
        })
    }

    #[cfg(test)]
    fn try_acquire_slot(&self, key: String) -> Option<SlotGuard> {
        let mut state = self.lock();
        self.acquire_slot_locked(&mut state, key)
    }

    /// Answers one `ask_agent` call of `ctx`'s invocation: the answer, its `conv_…` thread, and
    /// the peer's consult invocation id.
    ///
    /// # Errors
    /// The reason the asker reads when the question was refused or got no answer, plus the
    /// consult invocation id when one already ran.
    pub async fn ask(
        &self,
        store: &Arc<WorkspaceStore>,
        ctx: &ToolContext,
        args: AskAgentToolArgs,
    ) -> Result<(String, String, String), ConsultError> {
        let (scope, started, slot) = {
            let mut state = self.lock();
            let Some((scope, started)) = state
                .scopes
                .get(&ctx.invocation_id)
                .map(|(scope, started)| (Arc::clone(scope), Arc::clone(started)))
            else {
                return Err("No one can be consulted in this step.".to_owned().into());
            };
            let key = (ctx.session_id.as_ref())
                .map_or_else(|| ctx.run_id.as_str().to_owned(), |s| s.0.clone());
            let Some(slot) = self.acquire_slot_locked(&mut state, key) else {
                return Err(format!(
                    "{MAX_CONCURRENT_CONSULTS} consultations are already running in this session: \
                     decide on your own or ask again later."
                )
                .into());
            };
            (scope, started, slot)
        };
        // Claimed before the guard, so parallel asks never both pass `max_consults`.
        let max = scope.max_consults.unwrap_or(DEFAULT_MAX_CONSULTS);
        let claimed = started.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
            (n < max).then_some(n.saturating_add(1))
        });
        let claim = Claim(Arc::clone(&started), claimed.is_ok());
        let wanted = args.agent_id.as_str();
        let target_ref = (scope.peers.iter())
            .find(|(id, p)| id.as_str() == wanted || p.snapshot.agent_id.as_str() == wanted)
            .map(|(id, _)| id);
        let fallback_target;
        let target: &NodeId = if let Some(id) = target_ref {
            id
        } else {
            fallback_target = NodeId::new(wanted);
            &fallback_target
        };
        let line = scope.lines.iter().find(|l| &l.peer == target);
        let permit = check_consultation_guards(&ConsultRequest {
            chain: &scope.chain,
            target,
            lines: &scope.lines,
            // The atomic reservation below checks the message budget, not a read.
            used_messages: &BTreeMap::new(),
            consults_started: claimed.unwrap_or_else(|n| n),
            max_consults: scope.max_consults,
        })
        .map_err(|refusal| refusal.message())?;
        if !claim.1 {
            return Err(ConsultRefusal::InvocationLimit { max }.message().into());
        }
        let (Some(line), Some(peer)) = (line, scope.peers.get(target)) else {
            return Err(format!("{target} has no agent to consult.").into());
        };
        let conversation = ConversationRecord {
            id: conversation_id(&ctx.run_id, line),
            run_id: ctx.run_id.clone(),
            session_id: ctx.session_id.clone(),
            talk_line_id: permit.line_id,
            step_id: permit.step_id,
            from_node: ctx.node_id.clone(),
            to_node: target.clone(),
            from_agent_id: Some(scope.asker_agent_id.clone()),
            to_agent_id: Some(peer.snapshot.agent_id.clone()),
            max_messages: line.max_messages,
            used: 0,
            created_at_utc_ms: now_utc_ms(),
        };
        let reserved = store.db().reserve_message(&conversation).await;
        let Some(used_now) = reserved.map_err(internal)? else {
            return Err(ConsultRefusal::LimitReached {
                peer: conversation.to_node,
            }
            .message()
            .into());
        };
        let last = used_now >= line.max_messages;
        let (store, ctx) = (Arc::clone(store), ctx.clone());
        // Its own task, so the bookkeeping finishes even when the tool request is dropped.
        let task = tokio::spawn(async move {
            let _slot = slot;
            let conv_id = conversation.id.clone();
            let outcome = consult(&store, ctx, &scope, conversation, args, last).await;
            // A question that got no answer through no fault of the peer's gives its message
            // back, and its consult with it (when `claim` drops).
            match outcome {
                Ok(answered) => {
                    claim.keep();
                    Ok(answered)
                }
                Err(ConsultFailure::Refundable {
                    reason,
                    invocation_id,
                }) => {
                    if let Err(err) = store.db().refund_message(&conv_id).await {
                        return Err(ConsultError {
                            reason: internal(err),
                            invocation_id,
                        });
                    }
                    Err(ConsultError {
                        reason,
                        invocation_id,
                    })
                }
                Err(failure @ ConsultFailure::Consumed { .. }) => {
                    claim.keep();
                    Err(failure.into_consult_error())
                }
            }
        });
        task.await.map_err(internal)?
    }
}

/// One consult counted against the asker's `max_consults`: given back on drop while `.1` says
/// it is still held (it was claimed and not kept).
struct Claim(Arc<AtomicU32>, bool);

impl Claim {
    fn keep(mut self) {
        self.1 = false;
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if self.1 {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// The peer node's own prompt as its standing instructions in a consult: its template's words
/// with its static values, as its work run renders them, and every slot a run fills left empty
/// (its inputs, the brief, the session's context, the peers it may ask, the Multi-agent line),
/// since the question is the consult's task, never the node's work. `None` when no words are
/// left, and when no flow node or session set the main prompt: the agent's own task template is
/// work to do, not what to answer. A peer without a planned template (an answer-only peer) has
/// its resolved main prompt.
fn standing_instructions(
    peer: &PlannedNode,
    workdir: &Path,
    run_id: &RunId,
    node_id: &NodeId,
) -> Option<String> {
    if !peer.own_main_prompt {
        return None;
    }
    let joined: String;
    let (template, statics) = if let Some(planned) = &peer.template {
        (planned.template.as_str(), Some(&planned.vars))
    } else {
        let own = (peer.prompt.main_parts.iter())
            .filter(|p| p.origin == PromptPartOrigin::MainTemplate)
            .map(|p| p.content.as_str());
        joined = own.collect::<Vec<_>>().join("\n\n");
        (joined.as_str(), None)
    };
    let no_inputs = BTreeMap::new();
    let mut vars = flow_engine::project_rules::node_prompt_variables(statics, &no_inputs);
    vars.retain(|key, _| !slot_recorded_apart(key, true));
    let workdir = workdir.to_string_lossy().into_owned();
    vars.insert("workdir", workdir.clone());
    vars.insert("project.root_path", workdir);
    vars.insert("node_id", node_id.as_str().to_owned());
    vars.insert("run_id", run_id.as_str().to_owned());
    let unset = |key: &str| !vars.contains_key(key);
    let parts = flow_engine::split_main_template(template, &vars, |_| false, unset);
    (parts.into_iter())
        .find(|p| p.origin == PromptPartOrigin::MainTemplate)
        .map(|p| p.content)
}

/// Runs the consult invocation of `peer` for one accepted question and records its messages.
async fn consult(
    store: &WorkspaceStore,
    ctx: ToolContext,
    scope: &ConsultScope,
    conversation: ConversationRecord,
    args: AskAgentToolArgs,
    last: bool,
) -> Result<(String, String, String), ConsultFailure> {
    let Some(peer) = scope.peers.get(&conversation.to_node) else {
        return Err(ConsultFailure::refundable(
            format!("{} has no agent to consult.", conversation.to_node),
            None,
        ));
    };
    let db = store.db();
    let fail = |err: crate::DaemonError| ConsultFailure::refundable(internal(err), None);
    let (asker, target) = (&conversation.from_node, &conversation.to_node);
    // A follow-up resumes the thread's consult session; a new thread starts a fresh one.
    let mut thread = (format!("conv_{}", uuid::Uuid::new_v4().simple()), None);
    if let Some(id) = args.conversation_id
        && let Some(session) = db
            .thread_session(&conversation.id, &id)
            .await
            .map_err(fail)?
    {
        thread = (id, session);
    }
    let (thread_id, resume) = thread;
    let message = |(sender, recipient): (&NodeId, &NodeId), kind, content: &str, inv: &str| {
        AgentMessageRecord {
            id: format!("msg_{}", uuid::Uuid::new_v4().simple()),
            conversation_id: conversation.id.clone(),
            thread_id: thread_id.clone(),
            sender: sender.clone(),
            recipient: recipient.clone(),
            kind,
            content: content.to_owned(),
            invocation_id: Some(inv.to_owned()),
            created_at_utc_ms: now_utc_ms(),
        }
    };
    let (ask, inv) = (&args.question, &ctx.invocation_id);
    let (turn, card) = (ctx.turn_id.as_ref(), ctx.card_id.as_ref());
    let invocation_id = format!("inv_{}", uuid::Uuid::new_v4().simple());
    let question = message((asker, target), Kind::Question, ask, inv);
    db.insert_agent_message(&question, turn, card)
        .await
        .map_err(fail)?;
    let asked = SessionEvent::ConsultAsked {
        conversation_id: conversation.id.clone(),
        thread_id: thread_id.clone(),
        from_node: asker.clone(),
        to_node: target.clone(),
        from_invocation_id: Some(inv.clone()),
        consult_invocation_id: Some(invocation_id.clone()),
        preview: crate::event_store::preview_240(ask),
    };
    crate::event_store::append_ctx(db, &ctx, asked)
        .await
        .map_err(|e| ConsultFailure::refundable(internal(e), None))?;

    let snapshot = &peer.snapshot;
    let backend = scope.runner.harnesses.get(&snapshot.provider);
    let caps = (backend.as_ref()).map_or_default(|backend| backend.harness_capabilities());
    let fork_from = match &resume {
        Some(_) => None,
        None => db
            .latest_work_session(&ctx.run_id, target)
            .await
            .map_err(fail)?,
    };
    let (mode, session, fork) = match (resume, fork_from) {
        (Some(conversation_id), _) if caps.resume || caps.session_resume => {
            let id = Some(conversation_id.clone());
            (ConversationMode::Resume { conversation_id }, id, None)
        }
        (_, Some(conversation_id)) if caps.fork || caps.session_fork => {
            let id = Some(conversation_id.clone());
            (ConversationMode::Fork { conversation_id }, id, Some(true))
        }
        (Some(_) | None, Some(_) | None) => (ConversationMode::Fresh, None, None),
    };
    let note = if last { LAST_MESSAGE_NOTE } else { "" };
    // A follow-up in the thread's own consult session told them already.
    let instructions = (!matches!(mode, ConversationMode::Resume { .. }))
        .then(|| standing_instructions(peer, &scope.working_dir, &ctx.run_id, target))
        .flatten();
    let how = if instructions.is_some() {
        BY_INSTRUCTIONS
    } else {
        " Answer from what you know and can read; change nothing."
    };
    let main_parts: Vec<ComposedPromptPart> = (instructions.map(|content| ComposedPromptPart {
        origin: PromptPartOrigin::MainTemplate,
        source: None,
        content,
    }))
    .into_iter()
    .chain([ComposedPromptPart {
        origin: PromptPartOrigin::PeerQuestion,
        source: Some(asker.as_str().to_owned()),
        content: format!("{asker} consults you while it works.{how}{note}\n\nQuestion: {ask}"),
    }])
    .collect();
    let prompt = (main_parts.iter().map(|p| p.content.as_str()))
        .collect::<Vec<_>>()
        .join("\n\n");
    let paths = store.paths();
    let scratch_dir = (paths.run_scratch_dir(&ctx.run_id, target))
        .unwrap_or_else(|| paths.runs.clone())
        .join(&invocation_id);
    let made = tokio::fs::create_dir_all(&scratch_dir).await;
    made.map_err(|err| fail(err.into()))?;
    let mut budgets = snapshot.budgets.clone();
    let cap = NonZeroU32::new(CONSULT_TIMEOUT_SECS).unwrap_or(NonZeroU32::MIN);
    budgets.timeout_secs = budgets.timeout_secs.min(cap);
    let system_parts = peer
        .consult_system_parts
        .as_deref()
        .unwrap_or(&peer.prompt.system_parts)
        .to_vec();
    let plan = InvocationPlan {
        invocation_id: invocation_id.clone(),
        kind: InvocationKind::Consult,
        run_id: ctx.run_id.clone(),
        node_id: target.clone(),
        agent_id: snapshot.agent_id.clone(),
        iteration: 1,
        session_id: ctx.session_id.clone(),
        turn_id: ctx.turn_id.clone(),
        card_id: ctx.card_id.clone(),
        parent_invocation_id: Some(ctx.invocation_id.clone()),
        conversation_id: Some(conversation.id.clone()),
        agent_snapshot: snapshot.clone(),
        // The peer's system prompt, its node's own words (`MainTemplate`) and the origin-labeled
        // peer question (`PeerQuestion`), as the CLI gets them.
        prompt: ComposedPromptBundle {
            system_parts,
            main_parts,
            warnings: Vec::new(),
        },
        invocation: AgentInvocation {
            read_only_dirs: scope.read_only_dirs.clone(),
            model: (!snapshot.model.is_empty()).then(|| snapshot.model.clone()),
            effort: snapshot.effort.clone(),
            system_prompt: snapshot.system_prompt.clone(),
            prompt,
            conversation: mode,
            permissions: ToolPermissions {
                edit: false,
                shell: false,
                ..snapshot.tools.clone()
            },
            working_dir: scope.working_dir.clone(),
            extra_dirs: Vec::new(),
            mcp_servers: Vec::new(),
            scratch_dir,
            resume_session_id: session,
            fork_session: fork,
            stdin_prompt: None,
            workspace_root: Some(ctx.workspace_root.clone()),
            // A consult is one short question and never asks another agent
            // (`invocation_rules.rs`), so it starts no sub-agent either.
            sub_agents: Some(false),
        },
        budgets,
        // Only the read tools of the peer's own grant (an asset worker's `list_templates`),
        // through the helper: never an MCP server, never `ask_agent`, so no sub-agents.
        grants: effective_tool_grants(InvocationKind::Consult, &peer.grants),
        expected_output: None,
        start_ref: None,
    };
    if let Some(backend) = backend
        && let Err(err) = backend.validate_invocation(&plan.invocation)
    {
        return Err(ConsultFailure::refundable(
            format!("{target} could not answer: {err}"),
            None,
        ));
    }
    let request = InvocationRequest {
        plan,
        owned_paths: None,
        check_command: None,
        publish_node_events: true,
        cancel: scope.cancel.child_token(),
        coordinator: None,
    };
    // The peer runs inside its asker's place in the concurrency pool: it never takes one of its
    // own, so it never waits in line and records no bypass event (FTR-QUEUE, as designed).
    let result = scope.runner.run(store, request).await;
    let detail = result.error_message.unwrap_or_default();
    match result.error_class {
        None => {}
        Some(Class::Cancelled) => {
            return Err(ConsultFailure::refundable(
                CANCELLED_MESSAGE.to_owned(),
                Some(invocation_id),
            ));
        }
        // The peer spent its time: the message stays spent.
        Some(Class::Timeout) => {
            return Err(ConsultFailure::consumed(
                format!("{target} did not answer: {detail}"),
                Some(invocation_id),
            ));
        }
        Some(_) => {
            return Err(ConsultFailure::refundable(
                format!("{target} could not answer: {detail}"),
                Some(invocation_id),
            ));
        }
    }
    let text = result.final_text.unwrap_or_default();
    let answer = message((target, asker), Kind::Answer, &text, &invocation_id);
    // The answer was given: from here on the message is spent even if recording fails.
    if let Err(err) = db.insert_agent_message(&answer, turn, card).await {
        return Err(ConsultFailure::consumed(internal(err), Some(invocation_id)));
    }
    let answered = SessionEvent::ConsultAnswered {
        conversation_id: conversation.id,
        thread_id: thread_id.clone(),
        from_node: target.clone(),
        to_node: asker.clone(),
        consult_invocation_id: Some(invocation_id.clone()),
        preview: crate::event_store::preview_240(&text),
    };
    if let Err(err) = crate::event_store::append_ctx(db, &ctx, answered).await {
        return Err(ConsultFailure::consumed(internal(err), Some(invocation_id)));
    }
    if let (true, Some(session_id)) = (last, ctx.session_id) {
        let event = SessionEvent::LimitReached {
            kind: LimitKind::Conversation,
            detail: format!(
                "The conversation between {} and {} used all its {} messages.",
                conversation.from_node, conversation.to_node, conversation.max_messages
            ),
            turn_id: ctx.turn_id,
        };
        let new = NewEvent::session(session_id, Some(ctx.run_id), event);
        if let Err(err) = db.event_store().append(new).await {
            return Err(ConsultFailure::consumed(internal(err), Some(invocation_id)));
        }
    }
    Ok((text, thread_id, invocation_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_map_prunes_idle_entries_across_many_keys() {
        let svc = ConsultationService::default();
        for i in 0..200 {
            let key = format!("ses_{i}");
            let guard = svc.try_acquire_slot(key);
            assert!(guard.is_some(), "slot {i} should be acquired");
            assert_eq!(svc.lock().slots.len(), 1);
            drop(guard);
            assert_eq!(svc.lock().slots.len(), 0);
        }
        assert!(svc.lock().slots.is_empty());
    }

    #[test]
    fn slots_cap_enforces_max_concurrent_and_prunes_only_when_last_guard_drops() {
        let svc = ConsultationService::default();
        let mut guards = Vec::new();
        for _ in 0..MAX_CONCURRENT_CONSULTS {
            let g = svc.try_acquire_slot("ses_shared".to_owned());
            assert!(g.is_some());
            guards.push(g);
        }
        assert!(
            svc.try_acquire_slot("ses_shared".to_owned()).is_none(),
            "exceeding MAX_CONCURRENT_CONSULTS must be refused"
        );
        assert_eq!(svc.lock().slots.len(), 1);

        // Dropping N-1 guards keeps the entry alive and frees a permit immediately.
        guards.pop();
        assert_eq!(svc.lock().slots.len(), 1);
        let reacquired = svc.try_acquire_slot("ses_shared".to_owned());
        assert!(reacquired.is_some());
        drop(reacquired);
        assert_eq!(svc.lock().slots.len(), 1);

        guards.clear();
        assert!(
            svc.lock().slots.is_empty(),
            "dropping the final guard must prune the idle slot"
        );
    }

    #[tokio::test]
    async fn concurrent_slot_acquire_and_drop_never_races_or_leaks()
    -> Result<(), Box<dyn std::error::Error>> {
        let svc = ConsultationService::default();
        let mut tasks = Vec::new();
        for worker in 0..16 {
            let svc = svc.clone();
            tasks.push(tokio::spawn(async move {
                for iter in 0..150 {
                    let key = format!("ses_{}", (worker + iter) % 8);
                    if let Some(guard) = svc.try_acquire_slot(key) {
                        tokio::task::yield_now().await;
                        drop(guard);
                    }
                }
            }));
        }
        for task in tasks {
            task.await?;
        }
        assert_eq!(
            svc.lock().slots.len(),
            0,
            "all slots must be pruned after concurrent acquire/drop storm"
        );
        Ok(())
    }
}
