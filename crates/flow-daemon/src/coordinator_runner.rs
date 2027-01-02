//! Who answers a session chat message (ORCHESTRATOR-04, ORCHESTRATOR-04B): a plain message runs
//! the flow's default responder or the app's coordinator (with the served commands it declares);
//! a leading `@mention` runs that flow agent from the session's base workspace as a read-only
//! consult (zero tools), forking its last CLI session for the active card when the harness can,
//! and records the question and answer as a user conversation pair without node-to-node consult
//! events. Both require a CLI whose class holds a reply to its tool limits. One reply runs at a
//! time in a chat thread: a message that comes meanwhile is answered by one follow-up resolving
//! that newest message's own route. A session paused for a reason, an ended one and an emergency
//! stop under way start no CLI: one `System` note says why. Stop now and Cancel of the session,
//! an emergency stop and a stopping daemon cut a reply in flight.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use flow_contracts::{
    AgentAttribution, AgentId, AgentInvocation, AgentNotRunnableReason as NotRunnable,
    AgentOverride, AgentProfile, AgentRuntimeConfig, ArtifactFilter, BoardColumn,
    COORDINATOR_CHAT_HISTORY_MAX, COORDINATOR_NODE_ID, CardId, ChatDispatchHook,
    ChatDispatchRequest, ChatId, ChatMessage, ChatRole, ChatRoute, ComposedPromptBundle,
    ComposedPromptPart, ContractError, ContractResult, ConversationMode,
    CoordinatorCommandKind as Kind, CoordinatorSettings, CoordinatorUnavailable as Unavailable,
    DefaultCli, DefaultCliStatus, HarnessDescriptor, HarnessId, InvocationBudgets, NodeId,
    OverrideLayer, ProjectId, PromptPartOrigin, RunId, Session, SessionId, ToolGrantSet,
    ToolPermissions, generate_prefixed_ulid,
    harness::AdapterErrorClass as Class,
    now_utc_ms,
    session_runtime::{InvocationKind, InvocationPlan},
};
use flow_engine::{
    ProjectAgentChanges, ResolvedCoordinator, ToolServerRule, build_coordinator_prompt,
    chat_rules::session_mention_targets, check_coordinator_session_eligibility,
    coordinator_attribution, coordinator_commands_in_order, node_agent_layers, read_only_reply,
    resolve_agent_fallbacks, resolve_agent_settings, resolve_responder_profile,
    scrub_agent_chat_text,
};
use sqlx::Row;
use tokio_util::sync::CancellationToken;

use crate::{
    agent_configs::export_agent_config_file,
    chat_db::{NewChatMessage, post_chat_message},
    consultations::CONSULT_TIMEOUT_SECS,
    conversations_db::{UserConversationPair, user_conversation_id},
    coordinator_tools::{CoordinatorChatRef, served, session_state_json},
    emergency_stop::LooseCli,
    error::{DaemonError, Spec002ApiError},
    invocation_runner::{CoordinatorReply, InvocationRequest},
    preferences_routes::effective_preferences,
    questions_db as qdb,
    routes::AppState,
    run_manager::RunManager,
    secret_scan::detect_secret_pattern,
    sessions_routes::{find_session_store_for_write, load_agents_vec_for_scope},
    settings::read_coordinator_settings,
    workspace_stores::WorkspaceStore,
};
use flow_contracts::{
    AgentConfigFile, FallbackList, QuestionAnsweredBy, QuestionId, QuestionTarget, UserQuestion,
};
use flow_engine::question_rules as qr;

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
/// How long a stopping daemon waits for the replies it cut to end and store their notes.
const REPLY_STOP_WAIT: Duration = Duration::from_secs(5);
/// Added to a follow-up's prompt: its message is shown last though it came earlier.
const FOLLOW_UP_NOTE: &str = "The last message was sent before the replies above it were finished. Answer it, and any earlier message of the person that has no reply yet.";
/// Added to a direct `@mention` consult's system prompt.
const MENTION_CONSULT_RULES: &str = "You were @mentioned directly by the user as a read-only \
     consultation in the session's base workspace. Answer from what you know and can read; \
     change nothing.";

/// Who answers one user chat message: the coordinator/default responder or a `@mention` target.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ReplyTarget {
    Coordinator {
        responder: Option<AgentId>,
    },
    Mention {
        node_id: NodeId,
        agent_id: AgentId,
        question: String,
        active_card_id: Option<CardId>,
    },
}

/// One user chat message awaiting or claiming a reply in its thread.
#[derive(Clone, Debug, PartialEq, Eq)]
struct WaitingMessage {
    to: CoordinatorChatRef,
    seq: Option<i64>,
    target: ReplyTarget,
}

/// The chat replies in flight: at most one per chat thread, each with the newest message that
/// came meanwhile. It lives in the app state and holds ids, tokens and task handles only: the
/// responder is made at each message, so a bound kept there would never bite.
#[derive(Debug, Default)]
pub struct CoordinatorRuns(Arc<Mutex<Replies>>);

#[derive(Debug, Default)]
struct Replies {
    threads: Vec<Thread>,
    auto_answers: Vec<(SessionId, String, CancellationToken)>,
    next_id: u64,
    /// Every reply or auto-answer task, so a stopping daemon can wait for it.
    tasks: Vec<tokio::task::JoinHandle<()>>,
    closed: bool,
    /// A reply's longest time; `None`: [`CONSULT_TIMEOUT_SECS`].
    time_cap: Option<NonZeroU32>,
}

struct AutoAnswerGuard(
    Arc<Mutex<Replies>>,
    SessionId,
    String,
    Arc<dyn Fn() + Send + Sync>,
);

impl Drop for AutoAnswerGuard {
    fn drop(&mut self) {
        lock(&self.0)
            .auto_answers
            .retain(|a| !(a.0 == self.1 && a.1 == self.2));
        (self.3)();
    }
}

/// A chat thread with a reply in flight; `id` tells this claim from a later one.
#[derive(Debug)]
struct Thread {
    session_id: SessionId,
    chat_id: ChatId,
    id: u64,
    token: CancellationToken,
    /// The newest message that came while the reply ran: one follow-up answers it.
    waiting: Option<WaitingMessage>,
    /// Cut (Stop now, Cancel, a stopping daemon): nothing is handed over any more.
    stopped: bool,
}

/// What [`CoordinatorRuns::claim`] did with a message.
enum Claim {
    Started,
    Waits,
    Closed,
}

/// What follows a reply that ended in its thread.
enum Next {
    /// The claim ended; nothing waits.
    Done,
    /// The follow-up answers this message.
    Follow(WaitingMessage),
    /// The claim ended on a stop: this message gets a note saying why it is not answered.
    Unanswered(WaitingMessage),
}

fn lock(replies: &Mutex<Replies>) -> std::sync::MutexGuard<'_, Replies> {
    crate::lock::lock_mutex(replies)
}

/// Ends its claim when the reply task ends, however it ends (a panic too), so a later
/// message in the thread is answered.
struct ClaimGuard {
    replies: Arc<Mutex<Replies>>,
    chat_id: ChatId,
    id: u64,
}

impl Drop for ClaimGuard {
    fn drop(&mut self) {
        let (chat_id, id) = (&self.chat_id, self.id);
        lock(&self.replies)
            .threads
            .retain(|t| !(&t.chat_id == chat_id && t.id == id));
    }
}

impl CoordinatorRuns {
    /// Starts the reply task (`spawn`, given its claim) when no reply runs in `incoming`'s
    /// thread; otherwise `incoming` waits for the follow-up unless a higher-`seq` message is
    /// already waiting.
    fn claim(
        &self,
        session_id: &SessionId,
        incoming: WaitingMessage,
        token: CancellationToken,
        spawn: impl FnOnce(ClaimGuard) -> tokio::task::JoinHandle<()>,
    ) -> Claim {
        let mut replies = lock(&self.0);
        if replies.closed {
            return Claim::Closed;
        }
        let chat = incoming.to.chat_id.clone();
        if let Some(thread) = replies.threads.iter_mut().find(|t| t.chat_id == chat) {
            let older = (thread.waiting.as_ref())
                .and_then(|prev| prev.seq.zip(incoming.seq))
                .is_some_and(|(prev_seq, next_seq)| next_seq < prev_seq);
            if !older {
                thread.waiting = Some(incoming);
            }
            return Claim::Waits;
        }
        let id = replies.next_id;
        replies.next_id = id.wrapping_add(1);
        let (session_id, chat_id) = (session_id.clone(), chat.clone());
        let (waiting, stopped) = (None, false);
        (replies.threads).push(Thread {
            session_id,
            chat_id,
            id,
            token,
            waiting,
            stopped,
        });
        replies.tasks.retain(|task| !task.is_finished());
        let claim = ClaimGuard {
            replies: Arc::clone(&self.0),
            chat_id: chat,
            id,
        };
        // Spawned under the lock, so a stopping daemon cannot miss the task.
        replies.tasks.push(spawn(claim));
        Claim::Started
    }

    /// What follows claim `id`'s reply; `cut`: its own token was cancelled (an emergency stop),
    /// so, as after Stop now, Cancel or a stopping daemon, nothing is handed over.
    fn next(&self, chat_id: &ChatId, id: u64, cut: bool) -> Next {
        let mut replies = lock(&self.0);
        let closed = replies.closed;
        let at = (replies.threads.iter()).position(|t| &t.chat_id == chat_id && t.id == id);
        let Some(thread) = at.and_then(|at| replies.threads.get_mut(at)) else {
            return Next::Done;
        };
        let stopped = cut || closed || thread.stopped;
        match thread.waiting.take() {
            Some(waiting) if !stopped => Next::Follow(waiting),
            waiting => {
                replies
                    .threads
                    .retain(|t| !(&t.chat_id == chat_id && t.id == id));
                waiting.map_or(Next::Done, Next::Unanswered)
            }
        }
    }

    /// Gives claim `id` the token of its follow-up; `false` when it was cut meanwhile.
    fn arm(&self, chat_id: &ChatId, id: u64, token: CancellationToken) -> bool {
        let mut replies = lock(&self.0);
        let closed = replies.closed;
        let thread = (replies.threads.iter_mut()).find(|t| &t.chat_id == chat_id && t.id == id);
        let thread = thread.filter(|t| !t.stopped && !closed);
        thread.map(|t| t.token = token).is_some()
    }

    /// Cuts every reply in flight in session `session_id`; what waits gets one note.
    pub fn cut(&self, session_id: &SessionId) {
        for thread in (lock(&self.0).threads.iter_mut()).filter(|t| &t.session_id == session_id) {
            thread.stopped = true;
            thread.token.cancel();
        }
        self.cut_auto_answers(session_id);
    }

    pub fn cut_auto_answers(&self, sid: &SessionId) {
        for a in lock(&self.0).auto_answers.iter().filter(|a| &a.0 == sid) {
            a.2.cancel();
        }
    }

    pub fn auto_busy(&self, sid: &SessionId, inv: Option<&str>) -> bool {
        lock(&self.0)
            .auto_answers
            .iter()
            .any(|a| &a.0 == sid && inv.is_none_or(|i| a.1 == i))
    }

    /// For tests: a reply's longest time, [`CONSULT_TIMEOUT_SECS`] until set and never above it.
    pub fn set_time_cap(&self, secs: NonZeroU32) {
        lock(&self.0).time_cap = Some(secs);
    }

    fn time_cap(&self) -> NonZeroU32 {
        let consult = NonZeroU32::new(CONSULT_TIMEOUT_SECS).unwrap_or(NonZeroU32::MIN);
        (lock(&self.0).time_cap).map_or(consult, |set| set.min(consult))
    }

    fn is_closed(&self) -> bool {
        lock(&self.0).closed
    }

    /// A stopping daemon: no reply starts any more, every reply in flight is cut, and the
    /// tasks are awaited together (their notes stored) for at most [`REPLY_STOP_WAIT`].
    pub async fn shutdown(&self) {
        let tasks = {
            let mut replies = lock(&self.0);
            replies.closed = true;
            for thread in &mut replies.threads {
                thread.stopped = true;
                thread.token.cancel();
            }
            for auto in &replies.auto_answers {
                auto.2.cancel();
            }
            std::mem::take(&mut replies.tasks)
        };
        let all = futures_util::future::join_all(tasks);
        if tokio::time::timeout(REPLY_STOP_WAIT, all).await.is_err() {
            tracing::warn!("a chat reply did not end in time at shutdown");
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

    /// Resolves the flow agent addressed by a leading `@mention` on `node_id` in `session`,
    /// applying flow-node, project, and session overrides and enforcing `holds_tool_limits`.
    fn mention(
        &self,
        session: &Session,
        project_all: Option<&AgentOverride>,
        project_rows: &[(AgentId, AgentOverride)],
        node_id: &NodeId,
        fallback_agent_id: &AgentId,
    ) -> Result<ResolvedCoordinator, String> {
        let Some(launch) = session.launch_snapshot.as_ref() else {
            return Err(format!(
                "Nobody was asked: '{node_id}' is not an active agent of this session."
            ));
        };
        let targets = session_mention_targets(launch);
        let Some(target) = targets.iter().find(|t| &t.node_id == node_id) else {
            return Err(format!(
                "Nobody was asked: '{node_id}' is not an active agent of this session."
            ));
        };
        let label_trimmed = target.name.trim();
        let label = if label_trimmed.is_empty() {
            node_id.as_str()
        } else {
            label_trimmed
        };
        let agent_id = if target.agent_id.as_str().is_empty() {
            fallback_agent_id
        } else {
            &target.agent_id
        };
        let Some(profile) = self.agents.iter().find(|a| &a.id == agent_id) else {
            return Err(format!(
                "{label} could not answer: its agent '{agent_id}' is missing."
            ));
        };
        let binding = launch.flow.agents.iter().find(|n| &n.node_id == node_id);
        let clean = |ov: &AgentOverride| AgentOverride {
            enabled: None,
            ..ov.clone()
        };
        // The layers a run of this node takes ([`node_agent_layers`]), each with no switch.
        let own = binding.map(|b| [b.overrides.as_ref(), b.override_patch.as_ref()]);
        let own: Vec<&AgentOverride> = own.into_iter().flatten().flatten().collect();
        let project = ProjectAgentChanges {
            all_agents: project_all,
            by_agent: project_rows,
        };
        let session = (launch.node_overrides.iter().flatten())
            .rfind(|ov| &ov.node_id == node_id)
            .map(|ov| &ov.changes);
        let owned: Vec<(OverrideLayer, AgentOverride)> =
            node_agent_layers(Some(&profile.id), &own, project, session)
                .into_iter()
                .map(|(layer, ov)| (layer, clean(ov)))
                .collect();
        let layers: Vec<(OverrideLayer, &AgentOverride)> =
            owned.iter().map(|(l, o)| (*l, o)).collect();
        let settings = resolve_agent_settings(profile, &layers, &self.harnesses, &self.installed);
        let fallbacks = resolve_agent_fallbacks(profile, &layers).fallbacks;
        let name = &profile.name;
        let provider = settings.provider.clone();
        if !settings.runnable {
            let why = match &profile.runtime {
                AgentRuntimeConfig::CustomProgram { .. } => {
                    format!("{name} could not answer: it is a program of its own, not a CLI.")
                }
                AgentRuntimeConfig::CliHarness { .. }
                    if !self.harnesses.contains_key(&provider) =>
                {
                    format!(
                        "{name} could not answer: it names a CLI '{provider}' this app does not know."
                    )
                }
                AgentRuntimeConfig::CliHarness { .. } => {
                    let cli = (self.harnesses.get(&provider))
                        .map_or(provider.as_str(), |d| d.display_name.as_str());
                    format!("{name} could not answer: it needs {cli}, which is not installed.")
                }
            };
            return Err(why);
        }
        let resolved = ResolvedCoordinator {
            profile: profile.clone(),
            settings,
            fallbacks,
            commands: Vec::new(),
        };
        let cli =
            (self.harnesses.get(&provider)).map_or(provider.as_str(), |d| d.display_name.as_str());
        let why = format!(
            "{name} could not answer: it runs on {cli}, which cannot hold a reply to reading only."
        );
        read_only_reply(resolved, &self.harnesses).ok_or(why)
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

/// Answers session chat messages: plain messages via the default responder/coordinator, and
/// leading `@mention`s (`DirectConsult`) via that flow agent as a read-only consult.
pub struct CoordinatorResponder {
    pub state: AppState,
}

fn contract(err: impl std::fmt::Display) -> ContractError {
    ContractError::Other(err.to_string())
}

#[async_trait]
impl ChatDispatchHook for CoordinatorResponder {
    async fn dispatch(&self, request: ChatDispatchRequest) -> ContractResult<bool> {
        let target = match request.route {
            ChatRoute::DefaultResponder { agent_id } => ReplyTarget::Coordinator {
                responder: agent_id,
            },
            ChatRoute::DirectConsult {
                node_id,
                agent_id,
                question,
            } => ReplyTarget::Mention {
                node_id,
                agent_id,
                question,
                active_card_id: request.active_card_id,
            },
            ChatRoute::UnknownMention { .. } => return Ok(false),
        };
        let state = &self.state;
        let found = find_session_store_for_write(state, &request.session_id).await;
        let (store, session) = found.map_err(|err| contract(err.0.detail))?;
        let message = &request.message;
        let to = CoordinatorChatRef {
            chat_id: message.chat_id.clone(),
            in_reply_to: message.id.clone(),
        };
        let incoming = WaitingMessage {
            to: to.clone(),
            seq: message.seq,
            target,
        };
        let started = Box::pin(start_reply(state, &store, &session, incoming)).await;
        let Err(why) = started else {
            return Ok(true);
        };
        post_reply(&store, &session, &to, None, Err((why, None))).await;
        Ok(false)
    }
}

/// Flow-agent consult metadata for a `@mention` reply.
#[derive(Clone, Debug)]
struct MentionRun {
    node_id: NodeId,
    question: String,
    card_id: Option<CardId>,
    fork_cli_session: Option<String>,
}

/// A reply ready to run: who answers, the prompt and where the answer goes.
struct Prepared {
    session: Session,
    resolved: ResolvedCoordinator,
    prompt: ComposedPromptBundle,
    to: CoordinatorChatRef,
    reply: CoordinatorReply,
    mention: Option<MentionRun>,
    loose: LooseCli,
    cancel: CancellationToken,
}

/// The active card for a `@mention` consult: the card explicitly open when the message was sent,
/// else the single active card on the board (`InProgress`, `ToTest`, or `HumanReview`).
fn effective_active_card(session: &Session, requested: Option<&CardId>) -> Option<CardId> {
    if let Some(card_id) = requested {
        return Some(card_id.clone());
    }
    let mut active = session.cards.iter().filter(|c| {
        matches!(
            c.column,
            BoardColumn::InProgress | BoardColumn::ToTest | BoardColumn::HumanReview
        )
    });
    let first = active.next()?;
    active.next().is_none().then(|| first.id.clone())
}

/// Starts the reply to `incoming` and returns at once, or leaves the message for the follow-up of
/// the reply running in its thread. `Err`: why nobody answers, in words.
async fn start_reply(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    session: &Session,
    incoming: WaitingMessage,
) -> Result<(), String> {
    let reason = session.pause_reason.as_ref();
    check_coordinator_session_eligibility(session.status, reason).map_err(str::to_owned)?;
    let loose = state.emergency_stop.loose_clis().start();
    let loose = loose.ok_or_else(|| EMERGENCY_STOP.to_owned())?;
    let cancel = loose.token().child_token();
    let ready = Box::pin(prepare(
        state,
        store,
        session,
        &incoming.to,
        &incoming.target,
        (loose, cancel.clone()),
    ));
    let (ready, runs) = (ready.await?, state.run_manager.coordinator_runs());
    let (state, store) = (state.clone(), Arc::clone(store));
    let claim = runs.claim(&session.id, incoming, cancel, |claim| {
        tokio::spawn(answer_thread(state, store, claim, ready))
    });
    match claim {
        Claim::Started | Claim::Waits => Ok(()),
        Claim::Closed => Err(STOPPING.to_owned()),
    }
}

/// Who answers `to` and its prompt: the newest messages up to it, the session state and (for a
/// coordinator reply) its commands, or (for a `@mention`) a zero-tool consult with optional CLI
/// session fork; it will run under `run` (its loose-CLI handle and its token). Nothing starts.
async fn prepare(
    state: &AppState,
    store: &WorkspaceStore,
    session: &Session,
    to: &CoordinatorChatRef,
    target: &ReplyTarget,
    run: (LooseCli, CancellationToken),
) -> Result<Prepared, String> {
    let facts = read_facts(state, session.project_id.as_ref())
        .await
        .map_err(|_| NO_AGENTS.to_owned())?;
    let resolved = match target {
        ReplyTarget::Coordinator { responder } => {
            let settings = read_coordinator_settings(&state.data_dir)
                .await
                .map_err(|_| NO_SETTINGS.to_owned())?;
            facts.reply(responder.as_ref(), &settings)?
        }
        ReplyTarget::Mention {
            node_id, agent_id, ..
        } => {
            let (proj_all, proj_rows) = store
                .db()
                .list_project_agent_overrides()
                .await
                .unwrap_or_default();
            let all = proj_all.as_ref().map(|r| &r.override_patch);
            let rows: Vec<(AgentId, AgentOverride)> = proj_rows
                .into_iter()
                .filter_map(|r| r.agent_id.map(|id| (id, r.override_patch)))
                .collect();
            facts.mention(session, all, &rows, node_id, agent_id)?
        }
    };
    // The newest messages up to the one answered, one more than a prompt shows.
    let limit = u32::try_from(COORDINATOR_CHAT_HISTORY_MAX + 1).unwrap_or(u32::MAX);
    let thread = (store.db()).list_chat_messages_up_to(&to.chat_id, &to.in_reply_to, limit);
    let mut thread = thread.await.map_err(|_| NO_THREAD.to_owned())?;
    // The message answered comes last, after a reply that ended while it waited, and the
    // prompt says so.
    let moved = thread.last().is_some_and(|m| m.id != to.in_reply_to);
    thread.sort_by_key(|m| m.id == to.in_reply_to);
    let commands = match target {
        ReplyTarget::Coordinator { .. } => served_commands(&resolved),
        ReplyTarget::Mention { .. } => Vec::new(),
    };
    let reply = CoordinatorReply {
        session_id: session.id.clone(),
        commands,
        chat: Some(to.clone()),
    };
    let mut prompt = reply_prompt(store, session, &thread, &reply.commands).await;
    let mention = match target {
        ReplyTarget::Coordinator { .. } => None,
        ReplyTarget::Mention {
            node_id,
            question,
            active_card_id,
            ..
        } => {
            prompt.system_parts.push(ComposedPromptPart {
                origin: PromptPartOrigin::RuntimeFooter,
                source: Some("direct mention consult".to_owned()),
                content: MENTION_CONSULT_RULES.to_owned(),
            });
            let card_id = effective_active_card(session, active_card_id.as_ref());
            let can_fork = (facts.harnesses.get(&resolved.settings.provider))
                .is_some_and(|d| d.capabilities.fork || d.capabilities.session_fork);
            let fork_cli_session = if can_fork {
                (store.db())
                    .latest_node_cli_session(
                        &session.id,
                        node_id,
                        card_id.as_ref(),
                        session.active_turn_id.as_ref(),
                    )
                    .await
                    .ok()
                    .flatten()
            } else {
                None
            };
            let asked = if question.is_empty() {
                (thread.iter().find(|m| m.id == to.in_reply_to))
                    .map_or_else(String::new, |m| m.content.trim().to_owned())
            } else {
                question.clone()
            };
            Some(MentionRun {
                node_id: node_id.clone(),
                question: asked,
                card_id,
                fork_cli_session,
            })
        }
    };
    if moved {
        prompt.main_parts.push(ComposedPromptPart {
            origin: PromptPartOrigin::RuntimeFooter,
            source: Some("session chat follow-up".to_owned()),
            content: FOLLOW_UP_NOTE.to_owned(),
        });
    }
    let ((loose, cancel), session, to) = (run, session.clone(), to.clone());
    Ok(Prepared {
        session,
        resolved,
        prompt,
        to,
        reply,
        mention,
        loose,
        cancel,
    })
}

/// Runs its claim's reply, then one follow-up at a time for the newest message that came while
/// the one before ran, until none waits. Re-reads session eligibility before starting each CLI so
/// a message checked right before a stop and claimed right after spawns nothing. A reply that was
/// stopped hands nothing over: what waits gets one note saying why.
async fn answer_thread(
    state: AppState,
    store: Arc<WorkspaceStore>,
    claim: ClaimGuard,
    first: Prepared,
) {
    let (session_id, chat_id) = (first.session.id.clone(), claim.chat_id.clone());
    let runs = state.run_manager.coordinator_runs();
    let mut ready = Some(first);
    while let Some(now) = ready.take() {
        let (reply, cancel) = (now.reply.clone(), now.cancel.clone());
        let fresh = store
            .db()
            .get_session(&session_id, None)
            .await
            .ok()
            .flatten();
        let blocked = match &fresh {
            None => Some(None),
            Some(s) => check_coordinator_session_eligibility(s.status, s.pause_reason.as_ref())
                .err()
                .map(Some),
        };
        if cancel.is_cancelled() || runs.is_closed() || blocked.is_some() {
            let _held = now.loose;
            unanswered(&state, &store, &session_id, &now.to, blocked.flatten()).await;
            if let Next::Unanswered(waiting) = runs.next(&chat_id, claim.id, true) {
                unanswered(&state, &store, &session_id, &waiting.to, None).await;
            }
            return;
        }
        let run_id = RunId::new(generate_prefixed_ulid("chat"));
        let answer = Box::pin(run_reply(
            &state.run_manager,
            &store,
            &now.resolved,
            now.prompt,
            ReplyRunTarget {
                reply,
                mention: now.mention.as_ref(),
                run_id: &run_id,
                cancel: now.cancel,
            },
        ))
        .await;
        // Held until the hand-over is decided: a stop that comes while the answer is stored
        // still cancels this reply's token, so no new reply starts after it.
        let _held = now.loose;
        if let (Some(mention), Ok((text, _, invocation_id))) = (&now.mention, &answer) {
            let scrubbed = scrub_agent_chat_text(text);
            let pair = UserConversationPair {
                session_id: &now.session.id,
                chat_id: &now.to.chat_id,
                run_id: &run_id,
                to_node: &mention.node_id,
                to_agent_id: &now.resolved.profile.id,
                question: &mention.question,
                answer: &scrubbed,
                invocation_id,
                card_id: mention.card_id.as_ref(),
                created_at_utc_ms: now_utc_ms(),
            };
            if let Err(err) = store.db().record_user_conversation_pair(&pair).await {
                tracing::warn!(
                    chat_id = %now.to.chat_id,
                    error = %err,
                    "a user conversation pair was not stored"
                );
            }
        }
        let mention_node = now.mention.as_ref().map(|m| &m.node_id);
        post_reply(&store, &now.session, &now.to, mention_node, answer).await;
        while ready.is_none() {
            let waiting = match runs.next(&chat_id, claim.id, cancel.is_cancelled()) {
                Next::Done => return,
                Next::Follow(waiting) => waiting,
                Next::Unanswered(waiting) => {
                    unanswered(&state, &store, &session_id, &waiting.to, None).await;
                    return;
                }
            };
            ready = Box::pin(follow_up(&state, &store, &session_id, &waiting, claim.id)).await;
        }
    }
}

/// The follow-up reply to `waiting`, checked again now for *its* route (`Coordinator` vs
/// `Mention`). `None`: nobody answers it, and one note says why in the words a new message gets.
async fn follow_up(
    state: &AppState,
    store: &WorkspaceStore,
    session_id: &SessionId,
    waiting: &WaitingMessage,
    id: u64,
) -> Option<Prepared> {
    let to = &waiting.to;
    let Some(loose) = state.emergency_stop.loose_clis().start() else {
        unanswered(state, store, session_id, to, Some(EMERGENCY_STOP)).await;
        return None;
    };
    let cancel = loose.token().child_token();
    let runs = state.run_manager.coordinator_runs();
    let session = store
        .db()
        .get_session(session_id, None)
        .await
        .ok()
        .flatten();
    let eligible = session.as_ref().filter(|s| {
        check_coordinator_session_eligibility(s.status, s.pause_reason.as_ref()).is_ok()
    });
    let Some(session) = eligible.filter(|_| runs.arm(&to.chat_id, id, cancel.clone())) else {
        unanswered(state, store, session_id, to, None).await;
        return None;
    };
    match prepare(state, store, session, to, &waiting.target, (loose, cancel)).await {
        Ok(ready) => Some(ready),
        Err(why) => {
            unanswered(state, store, session_id, to, Some(&why)).await;
            None
        }
    }
}

/// The one note of a waiting message that no reply answers: `why`, or the words a new message
/// would get now (the session paused or ended, the app stopping), else that the reply stopped.
async fn unanswered(
    state: &AppState,
    store: &WorkspaceStore,
    session_id: &SessionId,
    to: &CoordinatorChatRef,
    why: Option<&str>,
) {
    let Ok(Some(session)) = store.db().get_session(session_id, None).await else {
        tracing::warn!(chat_id = %to.chat_id, "a waiting chat message's session is gone");
        return;
    };
    let reason = session.pause_reason.as_ref();
    let now = check_coordinator_session_eligibility(session.status, reason).err();
    let stopping = state
        .run_manager
        .coordinator_runs()
        .is_closed()
        .then_some(STOPPING);
    let held = (state.emergency_stop.loose_clis().is_stopping()).then_some(EMERGENCY_STOP);
    let why = why.or(now).or(stopping).or(held).unwrap_or(CUT);
    post_reply(store, &session, to, None, Err((why.to_owned(), None))).await;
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

/// The `System` note of a reply whose attempt `invocation_id` runs without its commands; a
/// run that answers no chat gets none.
pub(crate) async fn note_no_commands(
    store: &WorkspaceStore,
    reply: &CoordinatorReply,
    invocation_id: &str,
) {
    let Some(to) = &reply.chat else { return };
    if let Ok(Some(session)) = store.db().get_session(&reply.session_id, None).await {
        let why = (NO_COMMANDS_NOTE.to_owned(), Some(invocation_id.to_owned()));
        post_reply(store, &session, to, None, Err(why)).await;
    }
}

/// Stores the answer as the coordinator's (`ChatRole::Orchestrator`) or mentioned flow agent's
/// (`ChatRole::Agent` with `agent_node_id`) message, or the sentence saying why there is none
/// as a `System` note; either replies to the message the reply answers.
async fn post_reply(
    store: &WorkspaceStore,
    session: &Session,
    to: &CoordinatorChatRef,
    mention_node: Option<&NodeId>,
    answer: Result<Answered, (String, Option<String>)>,
) {
    let new = match (answer, mention_node) {
        (Ok((text, attribution, invocation_id)), Some(node_id)) => NewChatMessage {
            agent_node_id: Some(node_id.clone()),
            invocation_id: Some(invocation_id),
            attribution: Some(attribution),
            ..NewChatMessage::new(ChatRole::Agent, text)
        },
        (Ok((text, attribution, invocation_id)), None) => NewChatMessage {
            invocation_id: Some(invocation_id),
            attribution: Some(attribution),
            ..NewChatMessage::new(ChatRole::Orchestrator, text)
        },
        (Err((why, invocation_id)), _) => NewChatMessage {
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
        in_reply_to: Some(to.in_reply_to.clone()),
        ..new
    };
    if let Err(err) = post_chat_message(store, session, &to.chat_id, new).await {
        tracing::warn!(chat_id = %to.chat_id, error = %err, "a chat reply was not stored");
    }
}

/// What a run answered (as the CLI wrote it), who answered and the run's invocation id.
pub(crate) type Answered = (String, AgentAttribution, String);

/// Per-call reply parameters for [`run_reply`].
struct ReplyRunTarget<'a> {
    reply: CoordinatorReply,
    mention: Option<&'a MentionRun>,
    run_id: &'a RunId,
    cancel: CancellationToken,
}

/// One read-only CLI run of `resolved` on a prompt in the session's base workspace folder, with
/// no edit, shell or web tools, only the reply's commands (empty for a `@mention`), cut by its
/// token. Forks the active card's last CLI session when `mention` carries one.
async fn run_reply(
    runs: &RunManager,
    store: &WorkspaceStore,
    resolved: &ResolvedCoordinator,
    mut prompt: ComposedPromptBundle,
    target: ReplyRunTarget<'_>,
) -> Result<Answered, (String, Option<String>)> {
    let ReplyRunTarget {
        reply,
        mention,
        run_id,
        cancel,
    } = target;
    let registry = runs.harnesses();
    let (s, profile) = (&resolved.settings, &resolved.profile);
    let name = &profile.name;
    let not_runnable = || (format!("{name} cannot run on a CLI."), None);
    let mut snapshot = export_agent_config_file(profile, registry).ok_or_else(not_runnable)?;
    if let Some(backend) = registry.get(&s.provider) {
        backend.class_name().clone_into(&mut snapshot.harness_class);
    }
    snapshot.provider.clone_from(&s.provider);
    s.model
        .as_deref()
        .unwrap_or_default()
        .clone_into(&mut snapshot.model);
    let cap = runs.coordinator_runs().time_cap();
    let budgets = reply_budgets(&s.budgets, cap);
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
    let node_id = mention.map_or_else(|| NodeId::new(COORDINATOR_NODE_ID), |m| m.node_id.clone());
    let invocation_id = generate_prefixed_ulid("inv");
    let paths = store.paths();
    let scratch_dir = (paths.run_scratch_dir(run_id, &node_id))
        .unwrap_or_else(|| paths.runs.clone())
        .join(&invocation_id);
    let made = tokio::fs::create_dir_all(&scratch_dir).await;
    made.map_err(|_| {
        (
            format!("{name} could not start: its run folder was not made."),
            None,
        )
    })?;
    let (conversation, resume_session_id, fork_session) =
        match mention.and_then(|m| m.fork_cli_session.as_deref()) {
            Some(id) => (
                ConversationMode::Fork {
                    conversation_id: id.to_owned(),
                },
                Some(id.to_owned()),
                Some(true),
            ),
            None => (ConversationMode::Fresh, None, None),
        };
    let invocation = AgentInvocation {
        model: s
            .model
            .as_deref()
            .filter(|m| !m.is_empty())
            .map(str::to_owned),
        effort: s
            .effort
            .as_ref()
            .filter(|e| !e.as_str().is_empty())
            .cloned(),
        system_prompt: join(&prompt.system_parts),
        prompt: join(&prompt.main_parts),
        conversation,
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
        resume_session_id,
        fork_session,
        stdin_prompt: None,
        workspace_root: Some(paths.workspace_root.clone()),
        // A reply runs as a consult, which starts no sub-agent (the runner holds it so too).
        sub_agents: Some(false),
    };
    let conversation_id = mention.and_then(|m| {
        reply
            .chat
            .as_ref()
            .map(|to| user_conversation_id(&reply.session_id, &to.chat_id, &m.node_id))
    });
    let plan = InvocationPlan {
        invocation_id: invocation_id.clone(),
        kind: InvocationKind::Consult,
        run_id: run_id.clone(),
        node_id,
        agent_id: profile.id.clone(),
        iteration: 1,
        session_id: Some(reply.session_id.clone()),
        turn_id: None,
        card_id: mention.and_then(|m| m.card_id.clone()),
        parent_invocation_id: None,
        conversation_id,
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
    let runner = runs.invocation_runner();
    let result = runner.run(store, request).await;
    if let Some(class) = result.error_class {
        return Err((failed_words(class, name), Some(invocation_id)));
    }
    let moved = if result.meant_harness_id.is_some() {
        ran_on(store, &invocation_id).await
    } else {
        None
    };
    let (ran_provider, ran_model) = match &moved {
        Some((p, m)) => (p, Some(m.as_str()).filter(|m| !m.is_empty())),
        None => (&s.provider, s.model.as_deref().filter(|m| !m.is_empty())),
    };
    let descriptors: BTreeMap<HarnessId, HarnessDescriptor> = (runs.harnesses().descriptors())
        .into_iter()
        .map(|d| (d.harness_id.clone(), d))
        .collect();
    let attribution = coordinator_attribution(profile, ran_provider, ran_model, &descriptors);
    let text = result.final_text.unwrap_or_default();
    Ok((text, attribution, invocation_id))
}

async fn resolve_auto_responder(
    runs: &RunManager,
    store: &WorkspaceStore,
    s: &Session,
    resp: Option<&AgentId>,
) -> Result<ResolvedCoordinator, (Option<AgentId>, String)> {
    use crate::agent_configs as ac;
    use DefaultCliStatus::{ModelUnavailable, Ready};
    let no_cfg = || (resp.cloned(), NO_SETTINGS.to_owned());
    let dir = runs.data_dir().ok_or_else(no_cfg)?;
    let cfg = read_coordinator_settings(dir).await.map_err(|_| no_cfg())?;
    let who = resp.cloned().or_else(|| cfg.agent_id.clone());
    let user = (crate::settings::read_user_settings(dir).await)
        .map_err(|_| (who.clone(), NO_SETTINGS.into()))?;
    let mut inst = Vec::new();
    if let Some(c) = &runs.invocation_runner().detection {
        for d in c.get().await {
            if d.installed {
                inst.push(d.harness_id);
            }
        }
    }
    let descs = runs.harnesses().descriptors();
    let cli = flow_engine::resolve_preferences(&user, None, &descs, &inst).default_cli;
    let chosen = matches!(cli.status, Ready | ModelUnavailable);
    let mut agents = ac::preconfigured_agent_profiles();
    for id in [resp, cfg.agent_id.as_ref()].into_iter().flatten() {
        if let Ok(raw) = tokio::fs::read_to_string(ac::agent_config_path(dir, id)).await
            && detect_secret_pattern(&raw).is_none()
            && let Ok(c) = serde_json::from_str::<AgentConfigFile>(&raw)
            && c.agent_id == *id
            && let Ok(p) = ac::agent_profile_from_config_file(&c, runs.harnesses(), now_utc_ms())
        {
            agents.retain(|a| a.id != p.id);
            agents.push(p);
        }
    }
    if let Some(pid) = &s.project_id {
        let proj = (store.db().list_project_agents(pid).await)
            .map_err(|_| (who.clone(), NO_AGENTS.into()))?;
        agents.retain(|a| !proj.iter().any(|p| p.id == a.id));
        agents.extend(proj);
    }
    crate::plugin_definitions::hide_inactive_agents(dir, &mut agents).await;
    let map_d = |d: HarnessDescriptor| (d.harness_id.clone(), d);
    let facts = Facts {
        agents,
        harnesses: descs.into_iter().map(map_d).collect(),
        installed: inst.into_iter().collect(),
        default_cli: cli.effective.filter(|_| chosen),
    };
    let mut res = facts.reply(resp, &cfg).map_err(|w| (who, w))?;
    res.commands.clear();
    let holds = crate::limit_holds::active_holds(store.db().pool()).await;
    let held = |h: &HarnessId| holds.iter().any(|x| &x.harness_id == h);
    let mut open = res.fallbacks.entries().to_vec();
    open.retain(|e| !held(&e.harness_id));
    if held(&res.settings.provider) && !open.iter().any(|e| facts.installed.contains(&e.harness_id))
    {
        let msg = "A plan limit hold is active on the answering agent's CLI.".into();
        return Err((Some(res.profile.id), msg));
    }
    res.fallbacks = FallbackList::new(open).unwrap_or_default();
    Ok(res)
}

/// One read-only run of who answers in `session`'s chat (its flow's default responder, else the
/// app's coordinator) on `prompt`, with no commands, answering no chat, cut by `cancel` (a loose
/// CLI handle's token, HANDOVER-03C). `Err`: why there is no answer, in words.
pub(crate) async fn run_read_only_text(
    runs: &RunManager,
    store: &WorkspaceStore,
    session: &Session,
    prompt: ComposedPromptBundle,
    cancel: CancellationToken,
) -> Result<Answered, String> {
    let snap = session.launch_snapshot.as_ref();
    let responder = snap.and_then(|l| l.flow.default_responder_agent_id.as_ref());
    let resolved = resolve_auto_responder(runs, store, session, responder).await;
    let resolved = resolved.map_err(|(_, why)| why)?;
    let reply = CoordinatorReply {
        session_id: session.id.clone(),
        commands: Vec::new(),
        chat: None,
    };
    let run_id = RunId::new(generate_prefixed_ulid("txt"));
    let run = run_reply(
        runs,
        store,
        &resolved,
        prompt,
        ReplyRunTarget {
            reply,
            mention: None,
            run_id: &run_id,
            cancel,
        },
    );
    Box::pin(run).await.map_err(|(why, _)| why)
}

pub(crate) async fn dispatch_auto_answer(
    runs: &Arc<RunManager>,
    store: &Arc<WorkspaceStore>,
    s: &Session,
    inv: String,
    limit_held: bool,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<bool, DaemonError> {
    let db = store.db();
    let mut qs = db.list_pending_questions(Some(&s.id)).await?;
    qs.retain(|q| q.invocation_id == inv);
    let rmap = qdb::session_routed_questions(db, &s.id).await?;
    if qs.is_empty() || qs.iter().any(|q| rmap.contains_key(&q.id)) {
        return Ok(false);
    }
    let snap = s.launch_snapshot.as_ref();
    let resp = snap.and_then(|l| l.flow.default_responder_agent_id.as_ref());
    let res = if limit_held {
        Err((None, "A plan limit hold is active.".into()))
    } else {
        resolve_auto_responder(runs, store, s, resp).await
    };
    let res = match res {
        Ok(r) => r,
        Err((who, why)) => {
            let aid = who.or_else(|| resp.cloned());
            let agent_id = aid.unwrap_or_else(|| AgentId::new(COORDINATOR_NODE_ID));
            qdb::record_question_routed(store, s, &qs, QuestionTarget::Agent { agent_id }).await?;
            qdb::record_default_fallback(store, s, &qs, &scrub_agent_chat_text(&why)).await?;
            return Ok(true);
        }
    };
    let to = QuestionTarget::Agent {
        agent_id: res.profile.id.clone(),
    };
    let routed_qs = qdb::record_question_routed(store, s, &qs, to).await?;
    if routed_qs.is_empty() {
        return Ok(true);
    }
    let cid = qs.first().and_then(|q| q.card_id.as_ref());
    let card = s.cards.iter().find(|c| Some(&c.id) == cid);
    let all_q = db.list_session_questions(&s.id).await?;
    let decs = db.session_decisions(&s.id).await?;
    let prm = qr::build_auto_answer_prompt(&s.brief, card, &all_q, &decs, &routed_qs);
    let cr = &runs.coordinator_runs().0;
    let mut r = lock(cr);
    if r.closed || r.auto_answers.iter().any(|a| a.0 == s.id && a.1 == inv) {
        return Ok(false);
    }
    let (tok, sid) = (CancellationToken::new(), s.id.clone());
    r.auto_answers.push((sid.clone(), inv.clone(), tok.clone()));
    r.tasks.retain(|t| !t.is_finished());
    let g = AutoAnswerGuard(Arc::clone(cr), sid.clone(), inv.clone(), wake);
    let (r2, st) = (Arc::clone(runs), Arc::clone(store));
    r.tasks.push(tokio::spawn(async move {
        use check_coordinator_session_eligibility as elig;
        let _g = g;
        let get = || async {
            let s = st.db().get_session(&sid, None).await.ok()??;
            (s.yolo_enabled && elig(s.status, s.pause_reason.as_ref()).is_ok()).then_some(s)
        };
        if get().await.is_none() || tok.is_cancelled() || r2.stopping() {
            return;
        }
        let rep = CoordinatorReply {
            session_id: sid.clone(),
            commands: Vec::new(),
            chat: None,
        };
        let rid = RunId::new(generate_prefixed_ulid("ans"));
        let ans = run_reply(
            &r2,
            &st,
            &res,
            prm,
            ReplyRunTarget {
                reply: rep,
                mention: None,
                run_id: &rid,
                cancel: tok.clone(),
            },
        )
        .await;
        if tok.is_cancelled() || r2.stopping() {
            return;
        }
        let Some(fresh) = get().await else { return };
        let q_res = st.db().list_pending_questions(Some(&sid)).await;
        let mut pend = q_res.unwrap_or_default();
        pend.retain(|q| q.invocation_id == inv);
        if !pend.is_empty()
            && let Err(why) = apply_auto_answer(&st, &fresh, &routed_qs, &pend, ans).await
        {
            let _ = qdb::record_default_fallback(&st, &fresh, &pend, &why).await;
        }
    }));
    Ok(true)
}

/// Applies the agent's reply to the questions it was handed (`asked`). A question the person
/// answered while the agent ran is no longer in `pending`: it keeps the person's answer, and the
/// agent's answers to the others are kept.
async fn apply_auto_answer(
    store: &WorkspaceStore,
    fresh: &Session,
    asked: &[UserQuestion],
    pending: &[UserQuestion],
    answer: Result<Answered, (String, Option<String>)>,
) -> Result<(), String> {
    use QuestionAnsweredBy::Orchestrator;
    use flow_contracts::QuestionAnswerMode as M;
    let (raw, attribution, inv_id) = answer.map_err(|(w, _)| scrub_agent_chat_text(&w))?;
    // The runner masks a key before the reply is read here: a reply that holds the mark is
    // already free of it and is kept as it is.
    let has_sec = |s: &str| detect_secret_pattern(s).is_some();
    if has_sec(&raw) {
        return Err("The answering agent's reply held a secret pattern.".into());
    }
    let items = qr::parse_auto_answers(&raw, asked).map_err(|e| format!("Invalid reply: {e}"))?;
    let still = |id: &QuestionId| pending.iter().find(|q| &q.id == id);
    let kept: Vec<_> = items
        .iter()
        .filter_map(|(id, d)| Some((still(id)?, d)))
        .collect();
    if kept.is_empty() {
        return Ok(());
    }
    let clean = |s: &str| scrub_agent_chat_text(s).trim().to_owned();
    let (mut rows, mut to_user, mut lines) = (Vec::new(), Vec::new(), Vec::new());
    for (q, dec) in kept {
        let p = q.prompt_text.trim();
        match dec {
            qr::AutoAnswerDecision::Answered(mode, ans, reason) => {
                let r = clean(reason);
                let a = match mode {
                    M::FreeText => ans.as_deref().map(clean),
                    M::Choice | M::Default | M::YouDecide => ans.clone(),
                };
                let bad_ft = *mode == M::FreeText && a.as_deref().is_none_or(str::is_empty);
                if r.is_empty() || has_sec(&r) || a.as_deref().is_some_and(has_sec) || bad_ft {
                    return Err("The answering agent's reply failed safety validation.".into());
                }
                let s = a.as_deref().unwrap_or("left to the worker agent");
                lines.push(format!("\n- {p} — {s} ({r})"));
                let mut row = q.clone();
                (row.answer, row.answer_mode) = (a, Some(*mode));
                (row.answered_by, row.answer_reason) = (Some(Orchestrator), Some(r));
                (row.attribution, row.answered_at_utc_ms) =
                    (Some(attribution.clone()), Some(now_utc_ms()));
                rows.push(row);
            }
            qr::AutoAnswerDecision::NeedsHuman(reason) => {
                let r = reason.as_deref().map(clean).filter(|s| !s.is_empty());
                if r.as_deref().is_some_and(has_sec) {
                    return Err("The answering agent's reply held a secret pattern.".into());
                }
                let t = r.map_or_else(|| "left for you".into(), |r| format!("left for you ({r})"));
                lines.push(format!("\n- {p} — {t}"));
                to_user.push(q.clone());
            }
        }
    }
    let (a, h, tot) = (rows.len(), to_user.len(), rows.len() + to_user.len());
    if !rows.is_empty() && qdb::record_answers(store, fresh, rows).await.is_err() {
        return Err("Store failed.".into());
    }
    let _ = qdb::record_question_routed(store, fresh, &to_user, QuestionTarget::User).await;
    let cid = pending.first().and_then(|q| q.card_id.as_ref());
    let card = fresh.cards.iter().find(|c| Some(&c.id) == cid);
    let code = card.map_or_else(String::new, |c| format!(" on {}", c.code.trim()));
    let pl = |n| if n == 1 { "" } else { "s" };
    let head = match (a, h) {
        (a, 0) => format!("Auto-answered {a} question{}{code}:", pl(a)),
        (0, h) => format!("Left {h} question{}{code} for you:", pl(h)),
        (a, h) => format!("Auto-answered {a} of {tot} questions{code} ({h} left for you):"),
    };
    let body = scrub_agent_chat_text(&format!("{head}{}", lines.join("")));
    let mut msg = NewChatMessage::new(ChatRole::Orchestrator, body.chars().take(20_000).collect());
    (msg.invocation_id, msg.attribution) = (Some(inv_id), Some(attribution));
    let _ = post_chat_message(store, fresh, &flow_engine::default_chat_id(&fresh.id), msg).await;
    Ok(())
}

/// A reply's budgets: the agent's, with its time at most `cap` (a consult's, unless a test set it).
fn reply_budgets(budgets: &InvocationBudgets, cap: NonZeroU32) -> InvocationBudgets {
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
    fn a_replys_time_is_the_smaller_of_its_budget_and_its_cap() {
        let secs = |n| NonZeroU32::new(n).unwrap_or(NonZeroU32::MIN);
        let budgets = |n| InvocationBudgets {
            timeout_secs: secs(n),
            max_turns: None,
            max_consults: None,
        };
        let consult = CoordinatorRuns::default().time_cap();
        assert_eq!(consult, secs(CONSULT_TIMEOUT_SECS));
        assert_eq!(reply_budgets(&budgets(3600), consult).timeout_secs, consult);
        assert_eq!(reply_budgets(&budgets(60), consult).timeout_secs, secs(60));
    }

    /// A reply task that panics still ends its claim: the thread's next message starts a reply.
    #[tokio::test]
    async fn a_reply_task_that_panics_ends_its_claim() {
        use flow_contracts::ChatMessageId;

        let runs = CoordinatorRuns::default();
        let (sid, token) = (SessionId::new("ses_a"), CancellationToken::new());
        let waiting = |m: &str, seq: Option<i64>, target: ReplyTarget| WaitingMessage {
            to: CoordinatorChatRef {
                chat_id: ChatId::from("cht_a"),
                in_reply_to: ChatMessageId::from(m),
            },
            seq,
            target,
        };
        let coord = || ReplyTarget::Coordinator { responder: None };
        let panics = |claim: ClaimGuard| {
            tokio::spawn(async move {
                let _claim = claim;
                panic!("a reply task panics");
            })
        };
        assert!(matches!(
            runs.claim(&sid, waiting("m1", Some(1), coord()), token.clone(), panics),
            Claim::Started
        ));
        let since = std::time::Instant::now();
        while !lock(&runs.0).threads.is_empty() {
            assert!(
                since.elapsed() < Duration::from_secs(5),
                "the claim outlived its task"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let quiet = |claim: ClaimGuard| tokio::spawn(async move { drop(claim) });
        assert!(matches!(
            runs.claim(&sid, waiting("m2", Some(2), coord()), token, quiet),
            Claim::Started
        ));
    }

    /// Out-of-order `claim` calls keep the newest message by `seq` and preserve its own target
    /// (`Coordinator` vs `Mention`).
    #[tokio::test]
    async fn waiting_slot_keeps_the_highest_seq_and_its_own_target() {
        use flow_contracts::ChatMessageId;

        let runs = CoordinatorRuns::default();
        let (sid, token) = (SessionId::new("ses_a"), CancellationToken::new());
        let msg = |m: &str, seq: i64, target: ReplyTarget| WaitingMessage {
            to: CoordinatorChatRef {
                chat_id: ChatId::from("cht_a"),
                in_reply_to: ChatMessageId::from(m),
            },
            seq: Some(seq),
            target,
        };
        let hold = Arc::new(tokio::sync::Notify::new());
        let wait_hold = Arc::clone(&hold);
        let first = msg("m1", 1, ReplyTarget::Coordinator { responder: None });
        assert!(matches!(
            runs.claim(&sid, first, token.clone(), move |claim| {
                tokio::spawn(async move {
                    let _claim = claim;
                    wait_hold.notified().await;
                })
            }),
            Claim::Started
        ));
        let mention = ReplyTarget::Mention {
            node_id: NodeId::new("n_dev"),
            agent_id: AgentId::new("agt_dev"),
            question: "why?".to_owned(),
            active_card_id: Some(CardId::new("crd_1")),
        };
        // Higher-seq mention arrives before lower-seq plain message.
        let newer = msg("m3", 3, mention.clone());
        let older = msg("m2", 2, ReplyTarget::Coordinator { responder: None });
        let noop = |_: ClaimGuard| tokio::spawn(async {});
        assert!(matches!(
            runs.claim(&sid, newer, token.clone(), noop),
            Claim::Waits
        ));
        assert!(matches!(runs.claim(&sid, older, token, noop), Claim::Waits));
        let id = lock(&runs.0).threads.first().map_or(0, |t| t.id);
        match runs.next(&ChatId::from("cht_a"), id, false) {
            Next::Follow(got) => {
                assert_eq!(got.to.in_reply_to.as_str(), "m3");
                assert_eq!(got.seq, Some(3));
                assert_eq!(got.target, mention);
            }
            Next::Done | Next::Unanswered(_) => panic!("expected Follow(m3)"),
        }
        hold.notify_one();
    }
}
