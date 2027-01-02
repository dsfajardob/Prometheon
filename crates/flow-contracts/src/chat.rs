//! Session chat contracts (FTR-CHAT): the threads of a session and the messages the user,
//! the coordinator, the flow's agents and the app write in them.
//!
//! Threads, messages and attached files are workspace records. Threads and messages are rows of
//! the workspace store (`<workspace>/.prometheon/store.db`); an attached file is an
//! [`crate::ArtifactRecord`] of type `attachment` whose bytes are in the workspace's
//! content-addressed store ([`crate::WorkspacePaths`]). Nothing of a chat is kept in the app's
//! data folder.
//!
//! This module holds types only. No logic, no I/O.

use std::fmt;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    AgentAttribution, AgentId, CardId, ContractResult, NodeId, SessionAttachment, SessionId,
    generate_prefixed_ulid, impl_branded_id,
};

/// The most characters the text of one chat message may have. A character is a Unicode scalar
/// value (`str::chars`); the UI counts code points, not UTF-16 units.
pub const CHAT_MESSAGE_MAX_CHARS: u32 = 20_000;
/// The most files one chat message may carry.
pub const CHAT_MESSAGE_MAX_ATTACHMENTS: u32 = 10;
/// The largest one attached file may be, in bytes: 10 MiB, as for a file handed over at launch.
pub const CHAT_ATTACHMENT_MAX_BYTES: u64 = 10 * 1024 * 1024;
/// What the id of a session's default thread starts with; the session's id follows. The id is
/// derived and not generated, so the thread can be listed before it is stored (a `GET` never
/// writes) and the first message posted to it finds its session.
pub const DEFAULT_CHAT_ID_PREFIX: &str = "cht_default_";

/// One chat thread of a session: `cht_` and a ULID, or [`DEFAULT_CHAT_ID_PREFIX`] and the
/// session's id for the default thread. Attached files name it in `ArtifactRecord::chat_id`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct ChatId(pub String);
impl_branded_id!(ChatId);

impl ChatId {
    /// A new id for a thread the user opens besides the default one.
    #[must_use]
    pub fn generate() -> Self {
        Self(generate_prefixed_ulid("cht"))
    }
}

/// One chat message (`cmg_` and a ULID).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct ChatMessageId(pub String);
impl_branded_id!(ChatMessageId);

impl ChatMessageId {
    #[must_use]
    pub fn generate() -> Self {
        Self(generate_prefixed_ulid("cmg"))
    }
}

/// One conversation of a session. Every session has exactly one default thread and any number
/// of further ones the user opened. A row of the workspace store's `chats` table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ChatThread {
    pub id: ChatId,
    pub session_id: SessionId,
    /// What the thread switcher shows. Never empty: the daemon names a thread made without one.
    pub title: String,
    /// The session's default thread: the one the drawer opens on and the one the app itself
    /// posts to. It is listed from the session's first read on and stored with its first message.
    pub is_default: bool,
    /// When the thread was made, in milliseconds since the Unix epoch (UTC). For a default
    /// thread not stored yet: when its session was created.
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
}

/// Who wrote a chat message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ChatRole {
    /// The person using the app.
    User,
    /// The coordinator: whoever answers a message that mentions nobody (the flow's default
    /// responder, else the app's coordinator).
    Orchestrator,
    /// An agent of the session's flow answering a message that mentioned it.
    Agent,
    /// The app itself: the result of a command ("Paused session") or a note that nobody was
    /// asked. Never the output of a model.
    System,
}

/// One message of a thread, as the API gives it and as [`crate::SessionEvent::ChatMessage`]
/// carries it. A row of the workspace store's `chat_messages` table; never changed once stored.
/// Messages of a thread are listed in the order they were stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ChatMessage {
    pub id: ChatMessageId,
    pub chat_id: ChatId,
    pub role: ChatRole,
    /// The flow node whose agent wrote the message. Set exactly when `role` is `Agent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_node_id: Option<NodeId>,
    /// The text as written, at most [`CHAT_MESSAGE_MAX_CHARS`] characters for a user's
    /// message. Empty only when the message carries files.
    pub content: String,
    /// The message's files in the order they were attached: ids of `ArtifactRecord`s of type
    /// `attachment` whose `chat_id` is this thread (`GET /api/artifacts?chat_id=` lists them,
    /// `GET /api/artifacts/{id}/content` serves one). Empty when it has none.
    pub attachment_ids: Vec<String>,
    /// The user's message this one answers or closes: set on the reply of the coordinator or
    /// an agent and on a `System` note about a message nobody was asked for. `None` on a user's
    /// message and on a `System` message nobody asked for. A user's message that was dispatched
    /// is waiting until a message with its id here arrives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<ChatMessageId>,
    /// The CLI run the message comes from (`GET /api/invocations/{id}`): the run that wrote a
    /// reply, or the run whose command a `System` note records. Set by whoever ran the
    /// responder. `None` on a user's message and on a `System` message no command made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation_id: Option<String>,
    /// When the message was stored, in milliseconds since the Unix epoch (UTC).
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
    /// Which agent, CLI and model wrote the message. Set by whoever ran the responder, on
    /// every message a model wrote (`role` `Orchestrator` or `Agent`), and stored with the
    /// message. `None` on a user's or a `System` message, and on a message stored before
    /// attributions existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<AgentAttribution>,
    /// Its place in the store's order of messages (`chat_messages.seq`): a later message of a
    /// thread has a greater one. The daemon sets it on every message it answers or announces;
    /// a client shows a thread in this order, in order of arrival where it is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub seq: Option<i64>,
}

/// An agent of the session's flow that a message can address with a leading `@`: an agent node
/// of the flow as launched that has an agent bound, is switched on and is not a gate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ChatMentionTarget {
    /// The agent's node in the flow; `@<node_id>` addresses it.
    pub node_id: NodeId,
    /// The node's label in the flow; `@<name>` addresses it. Letter case is ignored, and where
    /// more than one name or id fits the start of a message the longest wins.
    pub name: String,
    /// The agent definition bound to the node.
    pub agent_id: AgentId,
}

/// Whom a user's message is for, read from its start and the session's flow. Worked out by the
/// pure chat rules; never stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatRoute {
    /// The message starts with `@` and a mention target: that node's agent is asked, as a
    /// read-only consult from the user.
    DirectConsult {
        node_id: NodeId,
        agent_id: AgentId,
        /// The message without its mention, trimmed: what the agent is asked. Empty when only
        /// files follow the mention.
        question: String,
    },
    /// The message starts with `@` and names no mention target. Nobody is asked; a `System`
    /// message lists `available_names` (the mention targets' names, in flow order).
    UnknownMention { available_names: Vec<String> },
    /// The message mentions nobody: it is for the coordinator. `agent_id` is the flow's
    /// `default_responder_agent_id` as launched; `None` leaves the choice to the app.
    DefaultResponder {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_id: Option<AgentId>,
    },
}

/// The limits a chat message is checked against, sent with the thread list so the composer
/// checks the same numbers the daemon does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ChatLimits {
    /// [`CHAT_MESSAGE_MAX_CHARS`].
    pub max_chars: u32,
    /// [`CHAT_MESSAGE_MAX_ATTACHMENTS`].
    pub max_attachments: u32,
    /// [`CHAT_ATTACHMENT_MAX_BYTES`].
    #[specta(type = specta_typescript::Number)]
    pub max_attachment_bytes: u64,
}

/// What `GET /api/sessions/{id}/chats` answers. Reads only: it stores nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionChatsResponse {
    /// The session's threads: the default one first, then the others, oldest first. Never
    /// empty.
    pub chats: Vec<ChatThread>,
    /// Whom a leading `@` can address, in flow order. Empty for a session without a flow.
    pub mention_targets: Vec<ChatMentionTarget>,
    /// The flow's `default_responder_agent_id` as launched. `None`: the flow names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_responder_agent_id: Option<AgentId>,
    pub limits: ChatLimits,
    /// Who would answer a message that mentions nobody, as resolved when this was read: the
    /// flow's default responder, else the app's coordinator ([`crate::CoordinatorSettings`]).
    /// Filled by the coordinator runner without starting a process or storing anything; the
    /// session's status plays no part. `None`: nobody can answer now, or no coordinator runner
    /// is registered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub responder: Option<AgentAttribution>,
}

/// Body of `POST /api/sessions/{id}/chats`: one more thread for the session. Answers the new
/// [`ChatThread`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CreateChatThreadRequest {
    /// `None` or blank: the daemon names the thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Body of `POST /api/chats/{id}/messages`: a message of the user. It needs text or a file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PostChatMessageRequest {
    /// The text, at most [`CHAT_MESSAGE_MAX_CHARS`] characters. Blank only with a file.
    pub content: String,
    /// The files to attach, at most [`CHAT_MESSAGE_MAX_ATTACHMENTS`] of at most
    /// [`CHAT_ATTACHMENT_MAX_BYTES`] each. As at launch, a file is named by a plain file name
    /// and carries its content as base64 (or a `data:` URL) in `path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<SessionAttachment>>,
    /// The card open in the UI when the message was sent. Transient: read when the message
    /// is routed to a consult and never stored with the message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_card_id: Option<CardId>,
}

/// What `POST /api/chats/{id}/messages` answers. The message also reaches every client as
/// [`crate::SessionEvent::ChatMessage`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PostChatMessageResponse {
    /// The user's message as stored.
    pub message: ChatMessage,
    pub route: ChatRoute,
    /// Whether someone was asked to answer. `false` for an unknown mention and while nobody
    /// answers that route: the UI then waits for no reply.
    pub dispatched: bool,
}

/// What `GET /api/chats/{id}/messages` answers: the thread's messages in the order they were
/// stored. Empty for a default thread that has no message yet.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ChatMessagesResponse {
    pub messages: Vec<ChatMessage>,
}

/// What chat persistence hands to the [`ChatDispatchHook`] once the user's message is stored
/// and its event is committed. Never built for [`ChatRoute::UnknownMention`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatDispatchRequest {
    pub session_id: SessionId,
    /// The user's message as stored.
    pub message: ChatMessage,
    pub route: ChatRoute,
    /// `PostChatMessageRequest::active_card_id`, passed on and not stored.
    pub active_card_id: Option<CardId>,
}

/// Whoever answers chat messages (the coordinator runner). Chat persistence knows only this
/// trait, so storing and listing messages works with nobody registered.
#[async_trait]
pub trait ChatDispatchHook: Send + Sync {
    /// Takes a user's message to answer. It must return as soon as the request is accepted or
    /// refused and never wait for a CLI: the reply comes later, as a stored message with
    /// `in_reply_to` set. `Ok(true)` when someone will answer; `Ok(false)` when nobody does
    /// (the implementation says why in a `System` message of its own).
    async fn dispatch(&self, request: ChatDispatchRequest) -> ContractResult<bool>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FlowConfigFile, FlowGraphUiMeta, SessionEvent};
    use serde_json::json;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn message(role: ChatRole) -> ChatMessage {
        ChatMessage {
            id: ChatMessageId::from("cmg_1"),
            chat_id: ChatId::from("cht_default_ses_1"),
            role,
            agent_node_id: (role == ChatRole::Agent).then(|| NodeId::from("node_qa")),
            content: "hello".to_owned(),
            attachment_ids: vec!["art_1".to_owned()],
            in_reply_to: (role != ChatRole::User).then(|| ChatMessageId::from("cmg_0")),
            invocation_id: (role == ChatRole::Agent).then(|| "inv_1".to_owned()),
            created_at_utc_ms: 1_700_000_000_000,
            attribution: None,
            seq: Some(7),
        }
    }

    /// Acceptance 1: the chat wire types and the event round-trip, name their roles in snake
    /// case, decode a payload without the optional fields and are exported to TypeScript.
    #[test]
    fn chat_wire_types_round_trip_and_are_exported() -> TestResult {
        for (role, wire) in [
            (ChatRole::User, "user"),
            (ChatRole::Orchestrator, "orchestrator"),
            (ChatRole::Agent, "agent"),
            (ChatRole::System, "system"),
        ] {
            let msg = message(role);
            let encoded = serde_json::to_value(&msg)?;
            assert_eq!(encoded["role"], wire);
            assert_eq!(serde_json::from_value::<ChatMessage>(encoded)?, msg);

            let event = SessionEvent::ChatMessage { message: msg };
            let encoded = serde_json::to_value(&event)?;
            assert_eq!(encoded["type"], "chat_message");
            assert_eq!(serde_json::from_value::<SessionEvent>(encoded)?, event);
        }

        let bare: ChatMessage = serde_json::from_value(json!({
            "id": "cmg_2", "chat_id": "cht_1", "role": "user", "content": "hi",
            "attachment_ids": [], "created_at_utc_ms": 1
        }))?;
        assert_eq!(
            (bare.agent_node_id, bare.in_reply_to, bare.invocation_id),
            (None, None, None)
        );
        assert_eq!(bare.seq, None);
        assert!(bare.attachment_ids.is_empty());

        let thread = ChatThread {
            id: ChatId::generate(),
            session_id: SessionId::from("ses_1"),
            title: "Chat".to_owned(),
            is_default: false,
            created_at_utc_ms: 2,
        };
        assert!(thread.id.as_str().starts_with("cht_"));
        assert!(!thread.id.as_str().starts_with(DEFAULT_CHAT_ID_PREFIX));
        let encoded = serde_json::to_string(&thread)?;
        assert_eq!(serde_json::from_str::<ChatThread>(&encoded)?, thread);

        let post: PostChatMessageRequest = serde_json::from_value(json!({ "content": "hi" }))?;
        assert_eq!((&post.attachments, &post.active_card_id), (&None, &None));
        assert_eq!(serde_json::to_value(&post)?, json!({ "content": "hi" }));
        let with_card = PostChatMessageRequest {
            active_card_id: Some(CardId::from("crd_1")),
            ..post
        };
        assert_eq!(serde_json::to_value(&with_card)?["active_card_id"], "crd_1");

        for route in [
            ChatRoute::DirectConsult {
                node_id: NodeId::from("node_qa"),
                agent_id: AgentId::from("agt_qa"),
                question: "why?".to_owned(),
            },
            ChatRoute::UnknownMention {
                available_names: vec!["QA".to_owned()],
            },
            ChatRoute::DefaultResponder { agent_id: None },
        ] {
            let encoded = serde_json::to_string(&route)?;
            assert_eq!(serde_json::from_str::<ChatRoute>(&encoded)?, route);
        }

        let ts = crate::export::render_typescript()?;
        for name in [
            "ChatThread",
            "ChatMessage",
            "ChatRole",
            "ChatRoute",
            "ChatMentionTarget",
            "SessionChatsResponse",
            "CreateChatThreadRequest",
            "PostChatMessageRequest",
            "PostChatMessageResponse",
            "ChatMessagesResponse",
        ] {
            assert!(ts.contains(&format!("export type {name} =")), "{name}");
        }
        assert!(ts.contains("type: \"chat_message\""));
        Ok(())
    }

    /// Acceptance 2: a flow definition written before the default responder existed loads
    /// unchanged and is written back without the key; a definition that names one keeps it.
    #[test]
    fn flow_default_responder_is_optional_on_file_and_graph() -> TestResult {
        let node =
            |id: &str| json!({ "node_id": id, "label": id, "position": { "x": 0.0, "y": 0.0 } });
        let old_file = json!({
            "schema_version": 1, "flow_id": "flow_1", "name": "Flow", "description": "",
            "is_template": false, "engine_class": "TurnRoundFlowEngine",
            "start_node": node("start"), "end_node": node("end"),
            "turns": [], "inputs": [], "agents": [], "loops": [], "connections": []
        });
        let old_meta = json!({ "turns": [], "is_template": false });

        let file: FlowConfigFile = serde_json::from_value(old_file.clone())?;
        assert_eq!(file.default_responder_agent_id, None);
        assert!(
            serde_json::to_value(&file)?
                .get("default_responder_agent_id")
                .is_none()
        );
        let meta: FlowGraphUiMeta = serde_json::from_value(old_meta.clone())?;
        assert_eq!(meta.default_responder_agent_id, None);
        assert!(
            serde_json::to_value(&meta)?
                .get("default_responder_agent_id")
                .is_none()
        );

        for mut raw in [old_file, old_meta] {
            raw["default_responder_agent_id"] = json!("agt_lead");
            let is_file = raw.get("flow_id").is_some();
            let (kept, written) = if is_file {
                let parsed: FlowConfigFile = serde_json::from_value(raw)?;
                let written = serde_json::to_value(&parsed)?;
                (parsed.default_responder_agent_id, written)
            } else {
                let parsed: FlowGraphUiMeta = serde_json::from_value(raw)?;
                let written = serde_json::to_value(&parsed)?;
                (parsed.default_responder_agent_id, written)
            };
            assert_eq!(kept, Some(AgentId::from("agt_lead")));
            assert_eq!(written["default_responder_agent_id"], "agt_lead");
        }
        Ok(())
    }
}
