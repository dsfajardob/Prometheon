//! Coordinator contracts (FTR-ORCHESTRATOR): the commands a session's coordinator may run, what
//! it may never do, the app's coordinator settings and who wrote a message a model wrote.
//!
//! The coordinator is the agent that answers a chat message that mentions nobody. It does not
//! drive a session: code does. Which agent it is and which commands it has is configuration: an
//! agent definition declares `coordinator_commands` ([`crate::AgentConfigFile`]), and
//! [`CoordinatorSettings`] or a flow's `default_responder_agent_id` names that agent by id. No
//! code names an agent, a role or a model.
//!
//! Where things are kept: [`CoordinatorSettings`] is app-level configuration, the `coordinator`
//! key of `{FLOW_DATA_DIR}/settings.json` ([`crate::DaemonSettingsFile`]). What a coordinator
//! run leaves behind (its reply, the note of a command, its invocation record) is a workspace
//! record in `<workspace>/.prometheon/store.db`. Nothing here is a credential: a coordinator run
//! reaches its tool server with a run ticket that exists in the daemon's memory only.
//!
//! This module holds types only. No logic, no I/O.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{AgentId, AgentNotRunnableReason, EffortId, FallbackList, HarnessId};

/// The most chat messages of a thread a coordinator's prompt carries: the newest ones, oldest
/// first, the message being answered included. A coordinator run resumes no CLI session, so
/// this is all it knows of the conversation.
pub const COORDINATOR_CHAT_HISTORY_MAX: usize = 20;

/// The node id every coordinator run is recorded under (`InvocationPlan::node_id`,
/// `InvocationRecord::node_id`), because the coordinator is no node of the session's flow. Its
/// runs are consults (`InvocationKind::Consult`) with a `session_id` and no `turn_id`; the Usage
/// view finds them by this id and names them after `InvocationRecord::agent_id`. An agent a
/// leading `@` addressed is recorded under its own flow node instead.
pub const COORDINATOR_NODE_ID: &str = "_coordinator";

/// One command a coordinator may be given. An agent definition lists the ones it has in
/// `coordinator_commands`. The snake case wire name is what the definition file holds and the
/// name of the tool on the coordinator's tool server. A command acts on the session its run's
/// ticket was issued for and on no other.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
#[serde(rename_all = "snake_case")]
pub enum CoordinatorCommandKind {
    /// Reads the session: its status, its turns, its cards and what waits for the user.
    SessionState,
    /// Reads one artifact of the session.
    ReadArtifact,
    /// Pauses the session as the user's Pause does: work already started finishes first.
    PauseSession,
    /// Resumes the session as the user's Resume does.
    ResumeSession,
    /// Adds a card to the Backlog. The card's author is the user, never the coordinator.
    CreateCard,
    /// Sends a card back to the Backlog as the user's own action does.
    ReturnCardToBacklog,
    /// Asks the agent of the flow's cards-producing step for more cards; what it delivers is
    /// put in the Backlog.
    RequestCardsStep,
}

impl CoordinatorCommandKind {
    /// Every command, in the order the UI and a prompt list them.
    pub const ALL: [Self; 7] = [
        Self::SessionState,
        Self::ReadArtifact,
        Self::PauseSession,
        Self::ResumeSession,
        Self::CreateCard,
        Self::ReturnCardToBacklog,
        Self::RequestCardsStep,
    ];

    /// The command's wire name: the value in an agent definition and the tool's name.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::SessionState => "session_state",
            Self::ReadArtifact => "read_artifact",
            Self::PauseSession => "pause_session",
            Self::ResumeSession => "resume_session",
            Self::CreateCard => "create_card",
            Self::ReturnCardToBacklog => "return_card_to_backlog",
            Self::RequestCardsStep => "request_cards_step",
        }
    }

    /// Whether the command changes the session. One that does leaves a `System` chat message
    /// saying what was done; one that only reads leaves none.
    #[must_use]
    pub const fn changes_session(self) -> bool {
        match self {
            Self::SessionState | Self::ReadArtifact => false,
            Self::PauseSession
            | Self::ResumeSession
            | Self::CreateCard
            | Self::ReturnCardToBacklog
            | Self::RequestCardsStep => true,
        }
    }
}

/// What no coordinator may do, whatever its definition declares: these stay the user's own
/// actions in the app. A coordinator asked for one answers where in the app it is done; the
/// tool server offers no tool for any of them and refuses a call that names one.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
#[serde(rename_all = "snake_case")]
pub enum CoordinatorForbiddenAction {
    /// Approving or rejecting a turn, a card or a review.
    Approve,
    /// Merging or delivering work.
    Merge,
    /// Choosing which cards are worked on.
    SelectCards,
    /// Cancelling or ending the session.
    Cancel,
}

impl CoordinatorForbiddenAction {
    /// Every forbidden action, in the order the UI and a prompt list them.
    pub const ALL: [Self; 4] = [Self::Approve, Self::Merge, Self::SelectCards, Self::Cancel];

    /// The action's wire name; a tool call that uses it as a tool name is refused.
    #[must_use]
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Merge => "merge",
            Self::SelectCards => "select_cards",
            Self::Cancel => "cancel",
        }
    }
}

/// One command as a coordinator run calls it: `command` is the tool's name and the other keys
/// are the tool's arguments (a `tools/call` with `name` and `arguments` reads as this once the
/// name is put beside the arguments). Keys this version does not know are ignored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum CoordinatorCommand {
    SessionState,
    ReadArtifact {
        /// An artifact of this session, by its id as `session_state` lists it.
        artifact_id: String,
    },
    PauseSession,
    ResumeSession,
    CreateCard {
        title: String,
        /// What the card asks for. May be empty.
        #[serde(default)]
        brief: String,
        /// `None`: the card has no acceptance criteria.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        acceptance_criteria: Option<Vec<String>>,
    },
    ReturnCardToBacklog {
        /// The card's code as `session_state` lists it; letter case is ignored.
        card_code: String,
        /// Why, shown on the card. `None`: no comment.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        comment: Option<String>,
    },
    RequestCardsStep {
        /// What the user wants more cards for, passed on to the cards-producing agent as
        /// written.
        request: String,
    },
}

impl CoordinatorCommand {
    /// Which declared command this call needs.
    #[must_use]
    pub const fn kind(&self) -> CoordinatorCommandKind {
        match self {
            Self::SessionState => CoordinatorCommandKind::SessionState,
            Self::ReadArtifact { .. } => CoordinatorCommandKind::ReadArtifact,
            Self::PauseSession => CoordinatorCommandKind::PauseSession,
            Self::ResumeSession => CoordinatorCommandKind::ResumeSession,
            Self::CreateCard { .. } => CoordinatorCommandKind::CreateCard,
            Self::ReturnCardToBacklog { .. } => CoordinatorCommandKind::ReturnCardToBacklog,
            Self::RequestCardsStep { .. } => CoordinatorCommandKind::RequestCardsStep,
        }
    }
}

/// Which agent, CLI and model wrote something: a chat message ([`crate::ChatMessage`]) or an
/// answer given for the user. Written once by the daemon code that ran the CLI, from the agent
/// as it was resolved for that run, and stored with the record it describes, so it stays true
/// after the agent, its CLI or the settings change. Shown as
/// `<agent_name> · <harness_display_name> · <model>`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AgentAttribution {
    /// The agent definition that ran.
    pub agent_id: AgentId,
    /// The agent's name when it ran.
    pub agent_name: String,
    /// The CLI harness of the attempt that answered (a fallback's when the run moved to one);
    /// the UI looks the model's label up in this harness's descriptor.
    pub harness_id: HarnessId,
    /// That harness's display name when it ran.
    pub harness_display_name: String,
    /// The model id the CLI was asked for. `None`: no model was named and the CLI used its own
    /// default, which the UI shows as the CLI's default and not as a model name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
}

/// The app's coordinator: who answers a chat message that mentions nobody in a session whose
/// flow names no `default_responder_agent_id`, and on which CLI and model. App-level
/// configuration: the `coordinator` key of `{FLOW_DATA_DIR}/settings.json`, read and written
/// only through `GET` and `PATCH /api/settings/orchestrator` (the body of the `PATCH` is this
/// struct as a whole: a key left out is unset). No other settings route names the key and a
/// settings write that is not this route keeps it as it is. It holds ids only and never a
/// secret. A settings file without the key reads as the default: every field `None`.
///
/// These choices apply to the app's coordinator only. A flow's own default responder runs as
/// its agent definition says.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CoordinatorSettings {
    /// The agent definition that coordinates. It must exist and declare at least one of
    /// `coordinator_commands`. `None`: the global agent definition that declares some; among
    /// several, the one whose id sorts first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    /// The CLI harness the coordinator runs on. `None`: the default CLI of Settings when one is
    /// chosen and installed, else the harness the agent definition names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_harness_id: Option<HarnessId>,
    /// The model id for that harness. `None`: the default CLI's model when the harness came
    /// from that setting; the agent definition's model when the harness is the definition's
    /// own; otherwise the harness catalog's `default_model`. Where that is unset too, no model
    /// is named and the CLI uses its own default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_override: Option<String>,
    /// The effort level, one the chosen model accepts. `None`: found the same way as the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort_override: Option<EffortId>,
    /// What a coordinator run moves to, in order, when its CLI is cut by a quota or an outage:
    /// at most [`crate::MAX_FALLBACKS`] entries, each a CLI, a model and optionally an effort
    /// (the typed list the invocation runner walks, not a list of bare model ids). `None`: the
    /// agent definition's own fallbacks. An empty list: none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_models: Option<FallbackList>,
}

/// Why no coordinator can answer now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CoordinatorUnavailable {
    /// No agent is chosen and no global agent definition declares `coordinator_commands`.
    NoAgent,
    /// The chosen agent does not exist (it was deleted) or declares no command.
    UnknownAgent { agent_id: AgentId },
    /// The agent cannot run on its CLI.
    NotRunnable { reason: AgentNotRunnableReason },
    /// The CLI cannot be given the coordinator's tool server (its harness capabilities have
    /// no `mcp`).
    NoToolServer { harness_id: HarnessId },
}

/// What `GET` and `PATCH /api/settings/orchestrator` answer. Worked out when asked, from the
/// settings, the agent definitions and the installed CLIs; reading it starts no process and
/// stores nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CoordinatorSettingsResponse {
    /// The settings as stored.
    pub settings: CoordinatorSettings,
    /// Who would answer now, with every `None` of the settings filled in. `None`: nobody
    /// (`unavailable` says why).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<AgentAttribution>,
    /// The effort that run would use. `None`: the CLI's own default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_effort: Option<EffortId>,
    /// The commands the resolved agent declares, in [`CoordinatorCommandKind::ALL`] order and
    /// without repeats. Empty when no agent is resolved.
    pub commands: Vec<CoordinatorCommandKind>,
    /// Set exactly when `resolved` is `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<CoordinatorUnavailable>,
}

#[cfg(test)]
mod tests {
    use super::CoordinatorCommandKind as Kind;
    use super::*;
    use crate::{
        AgentConfigFile, AgentUiMetadata, ChatMessage, DaemonSettingsFile, SessionChatsResponse,
    };
    use serde_json::{Value, json};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Acceptance 1: an agent definition declares its coordinator commands by wire name; a
    /// definition written before the key existed loads unchanged and is written back without
    /// it; the profile's metadata carries the list; a call reads as a typed command.
    #[test]
    fn agent_definitions_declare_coordinator_commands() -> TestResult {
        let old = json!({
            "schema_version": 1, "agent_id": "agt_lead", "name": "Lead", "role": "Lead",
            "category": "Product", "harness_class": "FakeHarness", "provider": "FakeCli",
            "model": "fake-small", "system_prompt": "", "main_prompt": "",
            "output_contract": { "kind": "any" },
            "tools": {
                "read": true, "edit": false, "shell": false, "web": false,
                "library_item_ids": []
            },
            "fallback_models": [], "fallback_when_judging": false, "capabilities": [],
            "budgets": { "timeout_secs": 300, "max_turns": null, "max_consults": null }
        });
        let file: AgentConfigFile = serde_json::from_value(old.clone())?;
        assert_eq!(file.coordinator_commands, None);
        assert_eq!(serde_json::to_value(&file)?, old);

        let names: Vec<&str> = Kind::ALL.iter().map(|kind| kind.wire_name()).collect();
        let mut declared = old;
        declared["coordinator_commands"] = json!(names);
        let file: AgentConfigFile = serde_json::from_value(declared.clone())?;
        assert_eq!(file.coordinator_commands.as_deref(), Some(&Kind::ALL[..]));
        assert_eq!(serde_json::to_value(&file)?, declared);

        let meta = AgentUiMetadata {
            coordinator_commands: file.coordinator_commands,
            ..AgentUiMetadata::default()
        };
        let encoded = serde_json::to_value(&meta)?;
        assert_eq!(encoded["coordinator_commands"], json!(names));
        assert_eq!(serde_json::from_value::<AgentUiMetadata>(encoded)?, meta);

        for action in CoordinatorForbiddenAction::ALL {
            let name = json!(action.wire_name());
            assert_eq!(serde_json::to_value(action)?, name);
            assert!(serde_json::from_value::<Kind>(name).is_err(), "{action:?}");
        }
        // As the tool server reads a `tools/call`: the tool's name put beside its arguments.
        let arguments = [
            json!({}),
            json!({ "artifact_id": "art_1" }),
            json!({}),
            json!({}),
            json!({ "title": "Add a test", "brief": "" }),
            json!({ "card_code": "C-2" }),
            json!({ "request": "More tests" }),
        ];
        for (kind, mut call) in Kind::ALL.into_iter().zip(arguments) {
            call["command"] = json!(kind.wire_name());
            let parsed: CoordinatorCommand = serde_json::from_value(call.clone())?;
            assert_eq!(parsed.kind(), kind);
            assert_eq!(serde_json::to_value(&parsed)?, call);
        }
        let reads = [Kind::SessionState, Kind::ReadArtifact];
        assert!(
            Kind::ALL
                .iter()
                .all(|kind| kind.changes_session() != reads.contains(kind))
        );
        let forbidden = json!({ "command": "approve" });
        assert!(serde_json::from_value::<CoordinatorCommand>(forbidden).is_err());
        Ok(())
    }

    /// Acceptance 2: the coordinator settings are five optional ids and nothing else, and the
    /// settings file keeps them under one optional key.
    #[test]
    fn coordinator_settings_hold_ids_only_and_may_be_left_out() -> TestResult {
        let unset: CoordinatorSettings = serde_json::from_value(json!({}))?;
        assert_eq!(unset, CoordinatorSettings::default());
        assert_eq!(serde_json::to_value(&unset)?, json!({}));

        let entry = json!({ "harness_id": "OtherCli", "model": "other-small" });
        let stored = json!({
            "agent_id": "agt_lead", "default_harness_id": "FakeCli",
            "model_override": "fake-small", "effort_override": "low", "fallback_models": [entry]
        });
        let full: CoordinatorSettings = serde_json::from_value(stored.clone())?;
        assert_eq!(serde_json::to_value(&full)?, stored);
        let too_many = json!({ "fallback_models": [entry, entry, entry, entry] });
        assert!(serde_json::from_value::<CoordinatorSettings>(too_many).is_err());

        let old_file: DaemonSettingsFile = serde_json::from_value(json!({ "schema_version": 1 }))?;
        assert_eq!(old_file.coordinator, None);
        assert_eq!(serde_json::to_value(&old_file)?.get("coordinator"), None);
        let file: DaemonSettingsFile = serde_json::from_value(json!({ "coordinator": stored }))?;
        assert_eq!(file.coordinator.as_ref(), Some(&full));
        assert_eq!(serde_json::to_value(&file)?["coordinator"], stored);

        // Zero secret fields: a field added to the settings stops this from compiling, so it
        // cannot arrive without being looked at here.
        let CoordinatorSettings {
            agent_id,
            default_harness_id,
            model_override,
            effort_override,
            fallback_models,
        } = full;
        assert!(agent_id.is_some() && default_harness_id.is_some() && model_override.is_some());
        assert!(effort_override.is_some() && fallback_models.is_some());

        let nobody = json!({
            "settings": {}, "commands": [], "unavailable": { "kind": "no_agent" }
        });
        let response: CoordinatorSettingsResponse = serde_json::from_value(nobody.clone())?;
        assert_eq!(response.unavailable, Some(CoordinatorUnavailable::NoAgent));
        assert_eq!(serde_json::to_value(&response)?, nobody);
        Ok(())
    }

    /// Acceptance 3: a chat message names who wrote it and the session's chat list who
    /// answers; a payload written before that still decodes; the types reach TypeScript.
    #[test]
    fn chat_messages_carry_an_optional_attribution() -> TestResult {
        let mut who = json!({
            "agent_id": "agt_lead", "agent_name": "Lead", "harness_id": "FakeCli",
            "harness_display_name": "Fake CLI"
        });
        let cli_default: AgentAttribution = serde_json::from_value(who.clone())?;
        assert_eq!(cli_default.model_id, None);
        assert_eq!(serde_json::to_value(&cli_default)?, who);
        who["model_id"] = json!("fake-small");
        let attribution: AgentAttribution = serde_json::from_value(who.clone())?;
        assert_eq!(attribution.model_id.as_deref(), Some("fake-small"));

        let bare = json!({
            "id": "cmg_1", "chat_id": "cht_1", "role": "orchestrator", "content": "Done.",
            "attachment_ids": [], "created_at_utc_ms": 1
        });
        let message: ChatMessage = serde_json::from_value(bare.clone())?;
        assert_eq!(message.attribution, None);
        assert_eq!(serde_json::to_value(&message)?, bare);
        let mut attributed = bare;
        attributed["attribution"] = who.clone();
        let message: ChatMessage = serde_json::from_value(attributed.clone())?;
        assert_eq!(message.attribution.as_ref(), Some(&attribution));
        assert_eq!(serde_json::to_value(&message)?, attributed);

        let limits = json!({ "max_chars": 1, "max_attachments": 1, "max_attachment_bytes": 1 });
        let mut chats: Value = json!({ "chats": [], "mention_targets": [], "limits": limits });
        let list: SessionChatsResponse = serde_json::from_value(chats.clone())?;
        assert_eq!(list.responder, None);
        chats["responder"] = who;
        let list: SessionChatsResponse = serde_json::from_value(chats)?;
        assert_eq!(list.responder, Some(attribution));

        let ts = crate::export::render_typescript()?;
        let types = "CoordinatorCommandKind CoordinatorForbiddenAction CoordinatorCommand \
            AgentAttribution CoordinatorSettings CoordinatorUnavailable CoordinatorSettingsResponse";
        for name in types.split_whitespace() {
            assert!(ts.contains(&format!("export type {name} =")), "{name}");
        }
        for field in [
            "coordinator_commands?: CoordinatorCommandKind[]",
            "attribution?: AgentAttribution",
            "responder?: AgentAttribution",
            "coordinator?: CoordinatorSettings",
        ] {
            assert!(ts.contains(field), "{field}");
        }
        Ok(())
    }
}
