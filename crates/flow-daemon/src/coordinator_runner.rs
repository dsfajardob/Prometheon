#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Who answers a plain session chat message (ORCHESTRATOR-04): one CLI run of the flow's
//! default responder or the app's coordinator, through the invocation runner, in the session's
//! own folder, with the served commands it declares. A session paused for a reason, an ended
//! one and an emergency stop under way start no CLI: one `System` note says why. Stop now and
//! Cancel of the session, and an emergency stop, cut a reply in flight.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Mutex, PoisonError},
};

use async_trait::async_trait;
use flow_contracts::{
    AgentAttribution, AgentId, AgentInvocation, AgentNotRunnableReason as NotRunnable,
    AgentProfile, ArtifactFilter, COORDINATOR_NODE_ID, ChatDispatchHook, ChatDispatchRequest,
    ChatMessage, ChatRole, ChatRoute, ComposedPromptBundle, ComposedPromptPart, ContractError,
    ContractResult, ConversationMode, CoordinatorCommandKind as Kind, CoordinatorSettings,
    CoordinatorUnavailable as Unavailable, DefaultCli, DefaultCliStatus, HarnessDescriptor,
    HarnessId, NodeId, ProjectId, PromptPartOrigin, RunId, Session, SessionId, ToolGrantSet,
    ToolPermissions, generate_prefixed_ulid,
    harness::AdapterErrorClass,
    session_runtime::{InvocationKind, InvocationPlan},
};
use flow_engine::{
    ResolvedCoordinator, build_coordinator_prompt, check_coordinator_session_eligibility,
    coordinator_attribution, coordinator_commands_in_order, resolve_responder_profile,
    scrub_agent_chat_text,
};
use sqlx::Row;
use tokio_util::sync::CancellationToken;

use crate::{
    agent_configs::export_agent_config_file,
    chat_db::{NewChatMessage, post_chat_message},
    coordinator_tools::{served, session_state_json},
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

/// The session chat replies in flight, by session: Stop now and Cancel cut them.
#[derive(Debug, Default)]
pub struct CoordinatorRuns(Mutex<Vec<(SessionId, CancellationToken)>>);

impl CoordinatorRuns {
    fn add(&self, session_id: SessionId, token: CancellationToken) {
        let mut runs = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        runs.retain(|(_, token)| !token.is_cancelled());
        runs.push((session_id, token));
    }

    /// Cuts every reply in flight in session `session_id`.
    pub fn cut(&self, session_id: &SessionId) {
        let mut runs = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        runs.retain(|(sid, token)| {
            if sid == session_id {
                token.cancel();
            }
            !token.is_cancelled()
        });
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
    ) -> Result<ResolvedCoordinator, Unavailable> {
        let (agents, harnesses, installed) = (&self.agents, &self.harnesses, &self.installed);
        let cli = self.default_cli.as_ref();
        resolve_responder_profile(responder, settings, agents, cli, harnesses, installed)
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
    state.chat_dispatch_hook()?;
    let settings = read_coordinator_settings(&state.data_dir).await.ok()?;
    let facts = read_facts(state, session.project_id.as_ref()).await.ok()?;
    let resolved = facts.resolve(responder, &settings).ok()?;
    Some(facts.attribution(&resolved))
}

/// Why nobody answers, in words.
fn unavailable_words(why: &Unavailable) -> String {
    let why = match why {
        Unavailable::NoAgent => "no agent declares coordinator commands".to_owned(),
        Unavailable::UnknownAgent { agent_id } => {
            format!("the coordinator '{agent_id}' is gone or declares no command")
        }
        Unavailable::NotRunnable { reason } => match reason {
            NotRunnable::HarnessNotInstalled { harness_id } => {
                format!("its CLI '{harness_id}' is not installed")
            }
            NotRunnable::UnknownHarness { harness_id } => format!("no CLI '{harness_id}' is known"),
            NotRunnable::CustomProgram => "a custom program runs no CLI".to_owned(),
        },
        Unavailable::NoToolServer { harness_id } => {
            format!("the CLI '{harness_id}' cannot be given the coordinator's commands")
        }
    };
    format!("Nobody answers in this chat: {why}. The coordinator is chosen in Settings.")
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
        let mut reply = CoordinatorReply {
            session_id: session.id.clone(),
            chat_id: message.chat_id.clone(),
            in_reply_to: message.id.clone(),
            commands: Vec::new(),
        };
        let reason = session.pause_reason.as_ref();
        let why = match check_coordinator_session_eligibility(session.status, reason) {
            Err(why) => why.to_owned(),
            Ok(()) => match state.emergency_stop.loose_clis().start() {
                None => EMERGENCY_STOP.to_owned(),
                Some(loose) => {
                    let settings = read_coordinator_settings(&state.data_dir).await;
                    let settings = settings.map_err(|err| contract(err.0.detail))?;
                    let facts = read_facts(state, session.project_id.as_ref()).await;
                    let facts = facts.map_err(|err| contract(err.0.detail))?;
                    match facts.resolve(responder.as_ref(), &settings) {
                        Err(why) => unavailable_words(&why),
                        Ok(resolved) => {
                            let thread = store.db().list_chat_messages(&message.chat_id).await;
                            let thread = thread.map_err(contract)?;
                            reply.commands = served_commands(&resolved);
                            let prompt = reply_prompt(&store, &session, &thread, &reply).await;
                            let cancel = loose.token().child_token();
                            let runs = state.run_manager.coordinator_runs();
                            runs.add(session.id.clone(), cancel.clone());
                            let state = state.clone();
                            tokio::spawn(async move {
                                let (to, cut) = (reply.clone(), cancel.clone());
                                let ran =
                                    run_coordinator(&state, &store, &resolved, prompt, to, cut);
                                let answer = ran.await;
                                cancel.cancel();
                                drop(loose);
                                post_reply(&store, &session, &reply, answer).await;
                            });
                            return Ok(true);
                        }
                    }
                }
            },
        };
        post_reply(&store, &session, &reply, Err((why, None))).await;
        Ok(false)
    }
}

/// The reply's prompt: the thread up to the message answered (the newest of it), the session
/// state and the reply's commands.
async fn reply_prompt(
    store: &WorkspaceStore,
    session: &Session,
    thread: &[ChatMessage],
    reply: &CoordinatorReply,
) -> ComposedPromptBundle {
    let answered = thread.iter().position(|m| m.id == reply.in_reply_to);
    let history = &thread[..answered.map_or(thread.len(), |at| at + 1)];
    let filter = ArtifactFilter {
        session_id: Some(session.id.clone()),
        ..ArtifactFilter::default()
    };
    let artifacts = store.db().list_artifacts(&filter).await.unwrap_or_default();
    let summary = session_state_json(session, &artifacts).to_string();
    build_coordinator_prompt(history, &summary, &reply.commands)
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
            ..NewChatMessage::new(ChatRole::Orchestrator, scrub_agent_chat_text(&text))
        },
        Err((why, invocation_id)) => NewChatMessage {
            invocation_id,
            ..NewChatMessage::new(ChatRole::System, why)
        },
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
    let not_runnable = || ("The coordinator cannot run on a CLI.".to_owned(), None);
    let mut snapshot = export_agent_config_file(profile, registry).ok_or_else(not_runnable)?;
    if let Some(backend) = registry.get(&s.provider) {
        snapshot.harness_class = backend.class_name().to_owned();
    }
    (snapshot.provider, snapshot.model) = (s.provider.clone(), s.model.clone().unwrap_or_default());
    (snapshot.effort, snapshot.budgets) = (s.effort.clone(), s.budgets.clone());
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
    made.map_err(|err| (format!("The coordinator could not start: {err}"), None))?;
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
        budgets: s.budgets.clone(),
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
    let inv = Some(invocation_id.clone());
    match result.error_class {
        None => {}
        Some(AdapterErrorClass::Cancelled) => return Err((CUT.to_owned(), inv)),
        Some(_) => {
            let detail = result.error_message.unwrap_or_default();
            let why = format!("The coordinator could not answer. {detail}");
            return Err((scrub_agent_chat_text(&why), inv));
        }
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
