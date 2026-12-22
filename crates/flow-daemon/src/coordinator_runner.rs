#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Who answers a plain session chat message (ORCHESTRATOR-04): one CLI run of the flow's
//! default responder or the app's coordinator, through the invocation runner, in the session's
//! own folder, only on a CLI whose class holds it to its tool limits, with the served commands
//! it declares. One reply runs at a time in a chat thread: a message that comes meanwhile is
//! answered by one follow-up when it ends. A session paused for a reason, an ended one and an
//! emergency stop under way start no CLI: one `System` note says why, in the agent's name and
//! never with the run's raw error. Stop now and Cancel of the session, an emergency stop and a
//! daemon that stops cut a reply in flight.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::{
    AgentAttribution, AgentId, AgentInvocation, AgentNotRunnableReason as NotRunnable,
    AgentProfile, ArtifactFilter, COORDINATOR_CHAT_HISTORY_MAX, COORDINATOR_NODE_ID,
    ChatDispatchHook, ChatDispatchRequest, ChatId, ChatMessage, ChatMessageId, ChatRole, ChatRoute,
    ComposedPromptBundle, ComposedPromptPart, ContractError, ContractResult, ConversationMode,
    CoordinatorCommandKind as Kind, CoordinatorSettings, CoordinatorUnavailable as Unavailable,
    DefaultCli, DefaultCliStatus, HarnessDescriptor, HarnessId, InvocationBudgets, NodeId,
    ProjectId, PromptPartOrigin, RunId, Session, SessionId, ToolGrantSet, ToolPermissions,
    generate_prefixed_ulid,
    harness::AdapterErrorClass as Class,
    session_runtime::{InvocationKind, InvocationPlan},
};
use flow_engine::{
    ResolvedCoordinator, ToolServerRule, build_coordinator_prompt,
    check_coordinator_session_eligibility, coordinator_attribution, coordinator_commands_in_order,
    read_only_reply, resolve_responder_profile, scrub_agent_chat_text,
};
use sqlx::Row;
use tokio_util::sync::CancellationToken;

use crate::{
    agent_configs::export_agent_config_file,
    chat_db::{NewChatMessage, post_chat_message},
    consultations::CONSULT_TIMEOUT_SECS,
    coordinator_tools::{served, session_state_json},
    emergency_stop::LooseCli,
    error::Spec002ApiError,
    invocation_runner::{CoordinatorReply, InvocationRequest},
    preferences_routes::effective_preferences,
    routes::AppState,
    sessions_routes::{find_session_store_for_write, load_agents_vec_for_scope},
    settings::read_coordinator_settings,
    workspace_stores::WorkspaceStore,
};

const EMERGENCY_STOP: &str = "An emergency stop is under way, so nobody answers in this chat now.";
const CUT: &str = "The reply was stopped before it was finished.";
/// Added to a reply's system prompt when its commands cannot be reached this time.
pub(crate) const NO_COMMANDS_THIS_REPLY: &str = "Your commands cannot be reached for this reply: \
     answer in words only, and if you were asked to change something, say it was not done.";
const NO_COMMANDS_NOTE: &str =
    "This reply cannot use its commands, so it answers in words only and changes nothing.";
const NO_SETTINGS: &str = "Nobody answers in this chat: the app's settings could not be read.";
const NO_AGENTS: &str = "Nobody answers in this chat: the agents could not be read.";
const NO_THREAD: &str = "Nobody answers in this chat: the chat could not be read.";
const STOPPING: &str = "The app is stopping, so nobody answers in this chat now.";
/// How long a stopping daemon waits for each reply it cut to end and store its note.
const REPLY_STOP_WAIT: Duration = Duration::from_secs(5);

/// The chat replies in flight: at most one per chat thread, each with the newest message that
/// came meanwhile. It lives in the app state and holds ids, tokens and task handles only: the
/// responder is made at each message, so a bound kept there would never bite.
#[derive(Debug, Default)]
pub struct CoordinatorRuns(Mutex<Replies>);

#[derive(Debug, Default)]
struct Replies {
    threads: Vec<Thread>,
    next_id: u64,
    /// Every reply task, so a stopping daemon can wait for it.
    tasks: Vec<tokio::task::JoinHandle<()>>,
    closed: bool,
}

/// A chat thread with a reply in flight; `id` tells this claim from a later one after a cut.
#[derive(Debug)]
struct Thread {
    session_id: SessionId,
    chat_id: ChatId,
    id: u64,
    token: CancellationToken,
    /// The newest message that came while the reply ran: one follow-up answers it.
    waiting: Option<ChatMessageId>,
}

/// What [`CoordinatorRuns::claim`] did with a message.
enum Claim {
    Started,
    Waits,
    Closed,
}

impl CoordinatorRuns {
    fn lock(&self) -> std::sync::MutexGuard<'_, Replies> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts the reply task (`spawn`, given the claim's id) when no reply runs in the thread;
    /// otherwise `message` waits for the follow-up, in place of any message waiting before.
    fn claim(
        &self,
        reply: &CoordinatorReply,
        token: CancellationToken,
        spawn: impl FnOnce(u64) -> tokio::task::JoinHandle<()>,
    ) -> Claim {
        let mut replies = self.lock();
        if replies.closed {
            return Claim::Closed;
        }
        let chat = &reply.chat_id;
        if let Some(thread) = replies.threads.iter_mut().find(|t| &t.chat_id == chat) {
            thread.waiting = Some(reply.in_reply_to.clone());
            return Claim::Waits;
        }
        let id = replies.next_id;
        replies.next_id = id.wrapping_add(1);
        let (session_id, chat_id) = (reply.session_id.clone(), chat.clone());
        let waiting = None;
        (replies.threads).push(Thread {
            session_id,
            chat_id,
            id,
            token,
            waiting,
        });
        replies.tasks.retain(|task| !task.is_finished());
        // Spawned under the lock, so a stopping daemon cannot miss the task.
        replies.tasks.push(spawn(id));
        Claim::Started
    }

    /// The message the follow-up answers, after claim `id`'s reply ended; `None` ends the claim
    /// (nothing waits, or the thread was cut or the daemon is stopping).
    fn next(&self, chat_id: &ChatId, id: u64) -> Option<ChatMessageId> {
        let mut replies = self.lock();
        let at = (replies.threads.iter()).position(|t| &t.chat_id == chat_id && t.id == id)?;
        let waiting = replies.threads.get_mut(at).and_then(|t| t.waiting.take());
        if waiting.is_none() {
            replies.threads.remove(at);
        }
        waiting
    }

    /// Gives claim `id` the token of its follow-up; `false` when the thread was cut meanwhile.
    fn arm(&self, chat_id: &ChatId, id: u64, token: CancellationToken) -> bool {
        let mut replies = self.lock();
        let thread = (replies.threads.iter_mut()).find(|t| &t.chat_id == chat_id && t.id == id);
        thread.map(|t| t.token = token).is_some()
    }

    /// Cuts every reply in flight in session `session_id` and drops the message it waits with.
    pub fn cut(&self, session_id: &SessionId) {
        let mut replies = self.lock();
        replies.threads.retain(|thread| {
            let cut = &thread.session_id == session_id;
            if cut {
                thread.token.cancel();
            }
            !cut
        });
    }

    /// A stopping daemon: no reply starts any more, every reply in flight is cut, and each
    /// task is awaited (its note stored) for at most [`REPLY_STOP_WAIT`].
    pub async fn shutdown(&self) {
        let tasks = {
            let mut replies = self.lock();
            replies.closed = true;
            for thread in replies.threads.drain(..) {
                thread.token.cancel();
            }
            std::mem::take(&mut replies.tasks)
        };
        for task in tasks {
            if tokio::time::timeout(REPLY_STOP_WAIT, task).await.is_err() {
                tracing::warn!("a chat reply did not end in time at shutdown");
            }
        }
    }
}

/// What resolving who answers reads; no process starts and nothing is stored.
pub(crate) struct Facts {
    pub agents: Vec<AgentProfile>,
    pub harnesses: BTreeMap<HarnessId, HarnessDescriptor>,
    installed: BTreeSet<HarnessId>,
    default_cli: Option<DefaultCli>,
}

pub(crate) async fn read_facts(
    state: &AppState,
    project_id: Option<&ProjectId>,
) -> Result<Facts, Spec002ApiError> {
    let detections = state.detection_cache.get().await.into_iter();
    let installed = detections.filter(|d| d.installed).map(|d| d.harness_id);
    // Only a default CLI the person chose stands in for the agent's own.
    let cli = effective_preferences(state, None).await?.default_cli;
    let chosen = matches!(
        cli.status,
        DefaultCliStatus::Ready | DefaultCliStatus::ModelUnavailable
    );
    Ok(Facts {
        agents: load_agents_vec_for_scope(state, project_id).await?,
        harnesses: harnesses(state),
        installed: installed.collect(),
        default_cli: cli.effective.filter(|_| chosen),
    })
}

fn harnesses(state: &AppState) -> BTreeMap<HarnessId, HarnessDescriptor> {
    let descriptors = state.harness_registry.descriptors().into_iter();
    descriptors.map(|d| (d.harness_id.clone(), d)).collect()
}

impl Facts {
    /// Who answers for `responder` (a flow's default responder; `None`: the app's coordinator).
    pub(crate) fn resolve(
        &self,
        responder: Option<&AgentId>,
        settings: &CoordinatorSettings,
        rule: ToolServerRule,
    ) -> Result<ResolvedCoordinator, Unavailable> {
        let (agents, harnesses, installed) = (&self.agents, &self.harnesses, &self.installed);
        let cli = self.default_cli.as_ref();
        resolve_responder_profile(responder, settings, agents, cli, harnesses, installed, rule)
    }

    /// Who answers a chat reply: a CLI without a tool server answers with no commands, and
    /// only a CLI whose class holds the reply to its tool limits answers at all. `Err`: the one
    /// sentence saying why nobody answers and where to choose who does.
    pub(crate) fn reply(
        &self,
        responder: Option<&AgentId>,
        settings: &CoordinatorSettings,
    ) -> Result<ResolvedCoordinator, String> {
        let find = |id: Option<&AgentId>| (self.agents.iter()).find(|a| Some(&a.id) == id);
        // A flow's own responder is chosen in the flow; anyone else in Settings.
        let choose = if find(responder).is_some() {
            "Choose who answers in the flow's Session defaults."
        } else {
            "Choose who answers in Settings > Orchestrator."
        };
        let who = find(responder).or_else(|| find(settings.agent_id.as_ref()));
        let name = who.map_or("the agent chosen to answer", |a| a.name.as_str());
        let resolved = self.resolve(responder, settings, ToolServerRule::Optional);
        let resolved = resolved.map_err(|why| unavailable_words(&why, name, choose))?;
        let (name, provider) = (resolved.profile.name.clone(), &resolved.settings.provider);
        let cli = (self.harnesses.get(provider)).map_or(provider.as_str(), |d| &d.display_name);
        let why = format!(
            "Nobody answers in this chat: {name} runs on {cli}, which cannot hold a reply to \
             reading only. {choose}"
        );
        read_only_reply(resolved, &self.harnesses).ok_or(why)
    }

    /// Who would answer before any run: the resolved CLI and model.
    pub(crate) fn attribution(&self, resolved: &ResolvedCoordinator) -> AgentAttribution {
        let (s, profile) = (&resolved.settings, &resolved.profile);
        let model = s.model.as_deref().filter(|m| !m.is_empty());
        coordinator_attribution(profile, &s.provider, model, &self.harnesses)
    }
}

/// The commands a reply is given: declared and served, in [`Kind::ALL`] order.
pub(crate) fn served_commands(resolved: &ResolvedCoordinator) -> Vec<Kind> {
    let ordered = coordinator_commands_in_order(&resolved.commands).into_iter();
    ordered.filter(|kind| served(*kind)).collect()
}

/// Who answers a plain message in `session` (whose flow names `responder`) now, for its chat
/// list; `None` when nobody can or no responder is registered. A read: no process, no write.
pub(crate) async fn responder_of(
    state: &AppState,
    session: &Session,
    responder: Option<&AgentId>,
) -> Option<AgentAttribution> {
    if !state.has_chat_dispatch() {
        return None;
    }
    let settings = read_coordinator_settings(&state.data_dir).await.ok()?;
    let facts = read_facts(state, session.project_id.as_ref()).await.ok()?;
    let resolved = facts.reply(responder, &settings).ok()?;
    Some(facts.attribution(&resolved))
}

/// Why nobody answers, in words: `name` is the agent meant to answer, `choose` where to choose.
fn unavailable_words(why: &Unavailable, name: &str, choose: &str) -> String {
    let why = match why {
        Unavailable::NoAgent => "no agent is set up to answer it".to_owned(),
        Unavailable::UnknownAgent { agent_id } => {
            format!("the agent '{agent_id}' chosen to answer is gone or has no chat commands")
        }
        Unavailable::NotRunnable { reason } => match reason {
            NotRunnable::HarnessNotInstalled { harness_id } => {
                format!("{name} needs the CLI '{harness_id}', which is not installed")
            }
            NotRunnable::UnknownHarness { harness_id } => {
                format!("{name} names a CLI '{harness_id}' this app does not know")
            }
            NotRunnable::CustomProgram => format!("{name} is a program of its own, not a CLI"),
        },
        Unavailable::NoToolServer { harness_id } => {
            format!("{name}'s CLI '{harness_id}' cannot be given its commands")
        }
    };
    format!("Nobody answers in this chat: {why}. {choose}")
}

/// Why a reply's run gave no answer, in one sentence: the details stay in the run.
fn failed_words(class: Class, name: &str) -> String {
    let why = match class {
        Class::Cancelled => return CUT.to_owned(),
        Class::Timeout => "it took longer than a reply may take",
        Class::RateLimit => "its CLI is out of quota or rate-limited for now",
        Class::ModelNotFound => "its CLI does not know the model it was given",
        Class::LocalServerUnreachable => "its local model server did not answer",
        Class::ToolServerUnreachable => "its commands could not be reached",
        Class::InvalidOutput => "its answer could not be read",
        Class::ProviderNotSupported => "its CLI cannot run a reply as it is set up",
        Class::Stuck => "it stopped making progress",
        Class::InternalError => "its run failed",
    };
    format!("{name} could not answer: {why}. Its run holds the details.")
}

/// Answers plain session chat messages; a mention (`DirectConsult`) is not its to answer.
pub struct CoordinatorResponder {
    pub state: AppState,
}

fn contract(err: impl std::fmt::Display) -> ContractError {
    ContractError::Other(err.to_string())
}

#[async_trait]
impl ChatDispatchHook for CoordinatorResponder {
    async fn dispatch(&self, request: ChatDispatchRequest) -> ContractResult<bool> {
        let responder = match &request.route {
            ChatRoute::DefaultResponder { agent_id } => agent_id.clone(),
            ChatRoute::DirectConsult { .. } | ChatRoute::UnknownMention { .. } => return Ok(false),
        };
        let state = &self.state;
        let found = find_session_store_for_write(state, &request.session_id).await;
        let (store, session) = found.map_err(|err| contract(err.0.detail))?;
        let message = &request.message;
        let reply = CoordinatorReply {
            session_id: session.id.clone(),
            chat_id: message.chat_id.clone(),
            in_reply_to: message.id.clone(),
            commands: Vec::new(),
        };
        let started = start_reply(state, &store, &session, &reply, responder).await;
        let Err(why) = started else {
            return Ok(true);
        };
        post_reply(&store, &session, &reply, Err((why, None))).await;
        Ok(false)
    }
}

/// A reply ready to run: who answers, the prompt and where the answer goes.
struct Prepared {
    session: Session,
    resolved: ResolvedCoordinator,
    prompt: ComposedPromptBundle,
    reply: CoordinatorReply,
    loose: LooseCli,
    cancel: CancellationToken,
}

/// Starts the reply to `to` and returns at once, or leaves the message for the follow-up of
/// the reply running in its thread. `Err`: why nobody answers, in words.
async fn start_reply(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    session: &Session,
    to: &CoordinatorReply,
    responder: Option<AgentId>,
) -> Result<(), String> {
    let reason = session.pause_reason.as_ref();
    check_coordinator_session_eligibility(session.status, reason).map_err(str::to_owned)?;
    let loose = state.emergency_stop.loose_clis().start();
    let loose = loose.ok_or_else(|| EMERGENCY_STOP.to_owned())?;
    let cancel = loose.token().child_token();
    let ready = prepare(
        state,
        store,
        session,
        to,
        responder.as_ref(),
        (loose, cancel.clone()),
    );
    let (ready, runs) = (ready.await?, state.run_manager.coordinator_runs());
    let (state, store) = (state.clone(), Arc::clone(store));
    let claim = runs.claim(to, cancel, |id| {
        tokio::spawn(answer_thread(state, store, responder, id, ready))
    });
    match claim {
        Claim::Started | Claim::Waits => Ok(()),
        Claim::Closed => Err(STOPPING.to_owned()),
    }
}

/// Who answers `to` and its prompt: the newest messages up to it, the session state and the
/// reply's commands; it will run under `run` (its loose-CLI handle and its token). Nothing starts.
async fn prepare(
    state: &AppState,
    store: &WorkspaceStore,
    session: &Session,
    to: &CoordinatorReply,
    responder: Option<&AgentId>,
    run: (LooseCli, CancellationToken),
) -> Result<Prepared, String> {
    let settings = read_coordinator_settings(&state.data_dir).await;
    let settings = settings.map_err(|_| NO_SETTINGS.to_owned())?;
    let facts = read_facts(state, session.project_id.as_ref()).await;
    let resolved = facts
        .map_err(|_| NO_AGENTS.to_owned())?
        .reply(responder, &settings)?;
    // The newest messages up to the one answered, one more than a prompt shows.
    let limit = u32::try_from(COORDINATOR_CHAT_HISTORY_MAX + 1).unwrap_or(u32::MAX);
    let thread = (store.db()).list_chat_messages_up_to(&to.chat_id, &to.in_reply_to, limit);
    let mut thread = thread.await.map_err(|_| NO_THREAD.to_owned())?;
    // The message answered comes last, after a reply that ended while it waited.
    thread.sort_by_key(|m| m.id == to.in_reply_to);
    let reply = CoordinatorReply {
        commands: served_commands(&resolved),
        ..to.clone()
    };
    let prompt = reply_prompt(store, session, &thread, &reply.commands).await;
    let ((loose, cancel), session) = (run, session.clone());
    Ok(Prepared {
        session,
        resolved,
        prompt,
        reply,
        loose,
        cancel,
    })
}

/// Runs claim `id`'s reply, then one follow-up at a time for the newest message that came
/// while the one before ran, until none waits.
async fn answer_thread(
    state: AppState,
    store: Arc<WorkspaceStore>,
    responder: Option<AgentId>,
    id: u64,
    first: Prepared,
) {
    let (session_id, chat_id) = (first.session.id.clone(), first.reply.chat_id.clone());
    let mut ready = Some(first);
    while let Some(now) = ready.take() {
        let (to, cancel) = (now.reply.clone(), now.cancel);
        let answer = run_coordinator(&state, &store, &now.resolved, now.prompt, to, cancel).await;
        drop(now.loose);
        post_reply(&store, &now.session, &now.reply, answer).await;
        while ready.is_none() {
            let runs = state.run_manager.coordinator_runs();
            let waiting = runs.next(&chat_id, id);
            let Some(waiting) = waiting else { return };
            let to = CoordinatorReply {
                session_id: session_id.clone(),
                chat_id: chat_id.clone(),
                in_reply_to: waiting,
                commands: Vec::new(),
            };
            ready = follow_up(&state, &store, &to, responder.as_ref(), id).await;
        }
    }
}

/// The follow-up reply to `to`, checked again now. `None`: nobody answers it, silently when
/// the session no longer takes a reply, a stop is under way or the thread was cut, with one
/// note for any other reason.
async fn follow_up(
    state: &AppState,
    store: &WorkspaceStore,
    to: &CoordinatorReply,
    responder: Option<&AgentId>,
    id: u64,
) -> Option<Prepared> {
    let session = store.db().get_session(&to.session_id, None).await.ok()??;
    let reason = session.pause_reason.as_ref();
    check_coordinator_session_eligibility(session.status, reason).ok()?;
    let loose = state.emergency_stop.loose_clis().start()?;
    let cancel = loose.token().child_token();
    if !(state.run_manager.coordinator_runs()).arm(&to.chat_id, id, cancel.clone()) {
        return None;
    }
    match prepare(state, store, &session, to, responder, (loose, cancel)).await {
        Ok(ready) => Some(ready),
        Err(why) => {
            post_reply(store, &session, to, Err((why, None))).await;
            None
        }
    }
}

/// The reply's prompt: the thread up to the message answered (the newest of it), the session
/// state and the reply's commands.
async fn reply_prompt(
    store: &WorkspaceStore,
    session: &Session,
    history: &[ChatMessage],
    commands: &[Kind],
) -> ComposedPromptBundle {
    let filter = ArtifactFilter {
        session_id: Some(session.id.clone()),
        ..ArtifactFilter::default()
    };
    let artifacts = store.db().list_artifacts(&filter).await.unwrap_or_default();
    let summary = session_state_json(session, &artifacts).to_string();
    build_coordinator_prompt(history, &summary, commands)
}

/// The `System` note of a reply whose attempt `invocation_id` runs without its commands.
pub(crate) async fn note_no_commands(
    store: &WorkspaceStore,
    reply: &CoordinatorReply,
    invocation_id: &str,
) {
    if let Ok(Some(session)) = store.db().get_session(&reply.session_id, None).await {
        let why = (NO_COMMANDS_NOTE.to_owned(), Some(invocation_id.to_owned()));
        post_reply(store, &session, reply, Err(why)).await;
    }
}

/// Stores the answer as the coordinator's message, or the sentence saying why there is none
/// as a `System` note; either replies to the message the reply answers.
async fn post_reply(
    store: &WorkspaceStore,
    session: &Session,
    reply: &CoordinatorReply,
    answer: Result<Answered, (String, Option<String>)>,
) {
    let new = match answer {
        Ok((text, attribution, invocation_id)) => NewChatMessage {
            invocation_id: Some(invocation_id),
            attribution: Some(attribution),
            ..NewChatMessage::new(ChatRole::Orchestrator, text)
        },
        Err((why, invocation_id)) => NewChatMessage {
            invocation_id,
            ..NewChatMessage::new(ChatRole::System, why)
        },
    };
    // A note can name an id from a hand-edited settings file: both are scrubbed.
    let new = NewChatMessage {
        content: scrub_agent_chat_text(&new.content),
        ..new
    };
    let new = NewChatMessage {
        in_reply_to: Some(reply.in_reply_to.clone()),
        ..new
    };
    if let Err(err) = post_chat_message(store, session, &reply.chat_id, new).await {
        tracing::warn!(chat_id = %reply.chat_id, error = %err, "a chat reply was not stored");
    }
}

/// What a run answered (as the CLI wrote it), who answered and the run's invocation id.
pub(crate) type Answered = (String, AgentAttribution, String);

/// One read-only CLI run of `resolved` on a prompt in the session's own folder, with no shell
/// and no network tools but the reply's commands, cut by its token. `Err`: the sentence to show
/// instead (a cut run's is [`CUT`]) and the run, if any. Who answered is the CLI and model of
/// the attempt that did: a fallback's when the run moved.
pub(crate) async fn run_coordinator(
    state: &AppState,
    store: &WorkspaceStore,
    resolved: &ResolvedCoordinator,
    mut prompt: ComposedPromptBundle,
    reply: CoordinatorReply,
    cancel: CancellationToken,
) -> Result<Answered, (String, Option<String>)> {
    let registry = state.harness_registry.as_ref();
    let (s, profile) = (&resolved.settings, &resolved.profile);
    let name = &profile.name;
    let not_runnable = || (format!("{name} cannot run on a CLI."), None);
    let mut snapshot = export_agent_config_file(profile, registry).ok_or_else(not_runnable)?;
    if let Some(backend) = registry.get(&s.provider) {
        snapshot.harness_class = backend.class_name().to_owned();
    }
    (snapshot.provider, snapshot.model) = (s.provider.clone(), s.model.clone().unwrap_or_default());
    let budgets = reply_budgets(&s.budgets);
    (snapshot.effort, snapshot.budgets) = (s.effort.clone(), budgets.clone());
    snapshot.system_prompt.clone_from(&s.system_prompt);
    snapshot.fallbacks = Some(resolved.fallbacks.clone());
    let own = ComposedPromptPart {
        origin: PromptPartOrigin::AgentSystem,
        source: Some(profile.id.as_str().to_owned()),
        content: s.system_prompt.clone(),
    };
    prompt.system_parts.insert(0, own);
    let join = |parts: &[ComposedPromptPart]| {
        let kept = parts
            .iter()
            .map(|p| p.content.trim())
            .filter(|c| !c.is_empty());
        kept.collect::<Vec<_>>().join("\n\n")
    };
    let run_id = RunId::new(generate_prefixed_ulid("chat"));
    let node_id = NodeId::new(COORDINATOR_NODE_ID);
    let invocation_id = generate_prefixed_ulid("inv");
    let paths = store.paths();
    let scratch_dir = (paths.run_scratch_dir(&run_id, &node_id))
        .unwrap_or_else(|| paths.runs.clone())
        .join(&invocation_id);
    let made = tokio::fs::create_dir_all(&scratch_dir).await;
    made.map_err(|_| {
        (
            format!("{name} could not start: its run folder was not made."),
            None,
        )
    })?;
    let invocation = AgentInvocation {
        model: s.model.clone().filter(|m| !m.is_empty()),
        effort: s.effort.clone().filter(|e| !e.as_str().is_empty()),
        system_prompt: join(&prompt.system_parts),
        prompt: join(&prompt.main_parts),
        conversation: ConversationMode::Fresh,
        permissions: ToolPermissions {
            edit: false,
            shell: false,
            web: false,
            ..s.tools.clone()
        },
        working_dir: paths.workspace_root.clone(),
        extra_dirs: Vec::new(),
        read_only_dirs: None,
        mcp_servers: Vec::new(),
        scratch_dir,
        resume_session_id: None,
        fork_session: None,
        stdin_prompt: None,
        workspace_root: Some(paths.workspace_root.clone()),
    };
    let plan = InvocationPlan {
        invocation_id: invocation_id.clone(),
        kind: InvocationKind::Consult,
        run_id,
        node_id,
        agent_id: profile.id.clone(),
        iteration: 1,
        session_id: Some(reply.session_id.clone()),
        turn_id: None,
        card_id: None,
        parent_invocation_id: None,
        conversation_id: None,
        agent_snapshot: snapshot,
        prompt,
        invocation,
        budgets,
        grants: ToolGrantSet::default(),
        expected_output: None,
        start_ref: None,
    };
    let request = InvocationRequest {
        plan,
        owned_paths: None,
        check_command: None,
        publish_node_events: true,
        cancel,
        coordinator: Some(reply),
    };
    let runner = state.run_manager.invocation_runner();
    let result = runner.run(store, request).await;
    if let Some(class) = result.error_class {
        return Err((failed_words(class, name), Some(invocation_id)));
    }
    let mut ran = (s.provider.clone(), s.model.clone().unwrap_or_default());
    if result.meant_harness_id.is_some()
        && let Some(moved) = ran_on(store, &invocation_id).await
    {
        ran = moved;
    }
    let model = Some(ran.1.as_str()).filter(|m| !m.is_empty());
    let attribution = coordinator_attribution(profile, &ran.0, model, &harnesses(state));
    let text = result.final_text.unwrap_or_default();
    Ok((text, attribution, invocation_id))
}

/// A reply's budgets: the agent's, with its time at most a consult's ([`CONSULT_TIMEOUT_SECS`]).
fn reply_budgets(budgets: &InvocationBudgets) -> InvocationBudgets {
    let cap = NonZeroU32::new(CONSULT_TIMEOUT_SECS).unwrap_or(NonZeroU32::MIN);
    InvocationBudgets {
        timeout_secs: budgets.timeout_secs.min(cap),
        ..budgets.clone()
    }
}

/// The CLI and model a moved run ended on, from its recorded agent snapshot.
async fn ran_on(store: &WorkspaceStore, invocation_id: &str) -> Option<(HarnessId, String)> {
    let row = sqlx::query("SELECT agent_snapshot_json FROM invocations WHERE id = ?1")
        .bind(invocation_id)
        .fetch_optional(store.db().pool())
        .await
        .ok()??;
    let raw: String = row.try_get("agent_snapshot_json").ok()?;
    let snapshot: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let text = |key: &str| snapshot.get(key)?.as_str().map(str::to_owned);
    let provider = HarnessId::new(text("provider")?);
    Some((provider, text("model").unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replys_time_is_the_smaller_of_its_budget_and_a_consults() {
        let secs = |n| NonZeroU32::new(n).unwrap_or(NonZeroU32::MIN);
        let budgets = |n| InvocationBudgets {
            timeout_secs: secs(n),
            max_turns: None,
            max_consults: None,
        };
        assert_eq!(
            reply_budgets(&budgets(3600)).timeout_secs,
            secs(CONSULT_TIMEOUT_SECS)
        );
        assert_eq!(reply_budgets(&budgets(60)).timeout_secs, secs(60));
    }
}
