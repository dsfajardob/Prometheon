//! Questions a working agent asks the person, and the decisions agents make themselves
//! (FTR-QUESTIONS).
//!
//! An agent asks through the `ask_user` app tool ([`AskUserToolInput`]). The call records one
//! [`UserQuestion`] per question and returns at once; the run then ends cleanly and its card
//! (or its step, for a question that belongs to no card) waits until every question of that
//! asking has an answer. Then the node runs again and is told the questions and their answers.
//! A question never times out, and a card that waits holds no place among the cards run at once.
//!
//! Questions and answers are workspace records: rows of the table `user_questions` of the
//! workspace store (`<workspace>/.prometheon/store.db`). Nothing of them is kept in the app's
//! data folder. The decisions an agent hands in with its output stay where they already are,
//! with the invocation's output (`invocations.output_json`): [`AgentDecisionRecord`] is how they
//! are read, not a second store.
//!
//! Every text here is written by an agent or by a person: it is refused when it holds a secret,
//! it is never a CLI option, and wherever it enters a prompt it is fenced as untrusted.
//!
//! This module holds types and one total function. No I/O.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{AgentAttribution, CardId, NodeId, QuestionId, SessionId, TurnId};

/// The most questions of one asking (one `ask_user` call) in a flow that sets no
/// `max_questions_per_asking`.
pub const QUESTIONS_PER_ASKING_DEFAULT: u32 = 5;
/// The highest `max_questions_per_asking` a flow may set.
pub const QUESTIONS_PER_ASKING_MAX: u32 = 8;
/// A question offers no answers to pick from (a free answer) or at least this many.
pub const QUESTION_CHOICES_MIN: u32 = 2;
/// The most answers a question offers to pick from.
pub const QUESTION_CHOICES_MAX: u32 = 4;
/// The most askings one node makes for one card, or for one turn when its questions belong to
/// no card. A run that asks past it is refused and told to decide itself.
pub const QUESTION_ROUNDS_MAX: u32 = 2;
/// The most characters (Unicode scalar values, `str::chars`) of a question's text, of its
/// rationale, of its default answer, of an answer in the person's own words and of an answer's
/// reason.
pub const QUESTION_TEXT_MAX_CHARS: u32 = 2_000;
/// The most characters (Unicode scalar values) of one offered answer.
pub const QUESTION_CHOICE_MAX_CHARS: u32 = 200;
/// What a question's id ([`QuestionId`]) starts with; `_` and a ULID follow.
pub const QUESTION_ID_PREFIX: &str = "qst";

/// Whether the agents of a flow, or of one of its steps, may ask the person: `question_policy`
/// on [`crate::FlowConfigFile`], [`crate::FlowGraphUiMeta`] and [`crate::FlowTurnDef`].
///
/// A step's value wins over its flow's; a step without one takes the flow's; a flow without
/// one means [`Self::Never`], so a flow written before this field runs as it did. Whatever the
/// policy, only a work run is offered `ask_user`: a consulted agent, a step's checker and an
/// agent whose verdict only advises a review never are. A step that lists its `app_tools` is
/// offered it only when that list names it too. In every case an agent is told never to leave a
/// question in its prose and to hand in what it decided itself as `decisions`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum QuestionAskingPolicy {
    /// `ask_user` is not offered: the agent settles every open point itself.
    #[default]
    Never,
    /// `ask_user` is offered, and the agent is told to ask only what it cannot settle from the
    /// request, the documents and its card, where a wrong guess would cost rework.
    WhenUnclear,
    /// `ask_user` is offered, and the agent is told to ask about every open point before it
    /// starts to work.
    Always,
}

impl QuestionAskingPolicy {
    /// Whether a work run under this policy is offered `ask_user`.
    #[must_use]
    pub const fn offers_ask_user(self) -> bool {
        match self {
            Self::Never => false,
            Self::WhenUnclear | Self::Always => true,
        }
    }
}

/// How a question was answered ([`UserQuestion::answer_mode`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum QuestionAnswerMode {
    /// One of the question's `choices`, word for word.
    Choice,
    /// The answerer's own words.
    FreeText,
    /// The question's `default_answer` was taken.
    Default,
    /// The person left it to the agent: there is no answer text, and the agent is told to
    /// decide itself and to hand the decision in with its output.
    YouDecide,
}

/// Who answered a question ([`UserQuestion::answered_by`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum QuestionAnsweredBy {
    /// The person.
    Human,
    /// The agent that answers for the person while the session's `auto_answer_questions` is on.
    Orchestrator,
    /// Nobody: that agent could not run, so the question's `default_answer` was taken.
    DefaultFallback,
}

/// One question an agent asked the person, with its answer once it has one. A row of
/// `user_questions` in the workspace store, written by the daemon only: when `ask_user` is
/// called (every field up to `asked_at_utc_ms`), and once when it is answered (the fields after
/// it, all in one write). An answered question is never answered again or edited.
///
/// It is pending while `answered_by` is `None`. Its asking is every question with the same
/// `invocation_id`; the node runs again only when no question of its asking is pending.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UserQuestion {
    pub id: QuestionId,
    pub session_id: SessionId,
    /// The turn whose run asked.
    pub turn_id: TurnId,
    /// The card the asking run worked on. `None`: the run worked on the step as a whole, and
    /// the question is answered on the turn and not on a card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    /// The flow node whose agent asked.
    pub node_id: NodeId,
    /// The CLI run that asked (`invocations.id`).
    pub invocation_id: String,
    /// Which asking of this node for this card (or for this turn, without a card) it belongs
    /// to: 1 for the first, never above [`QUESTION_ROUNDS_MAX`].
    pub round_number: u32,
    /// What makes the same question known again, also after a restart: the lowercase hex BLAKE3
    /// of the card's id (the turn's id without a card), the node's id and the question's text
    /// in lower case with every run of whitespace as one space, joined by a line feed. Unique
    /// in a session.
    pub dedup_key: String,
    /// The question, as the agent wrote it.
    pub prompt_text: String,
    /// Why the agent needs to know, as it wrote it. Never empty.
    pub rationale: String,
    /// The answers offered to pick from: none (a free answer), or [`QUESTION_CHOICES_MIN`] to
    /// [`QUESTION_CHOICES_MAX`] different ones.
    pub choices: Vec<String>,
    /// What the agent would take if nobody answered. Never empty; one of `choices` when there
    /// are any.
    pub default_answer: String,
    /// When the question was recorded, in milliseconds since the Unix epoch (UTC).
    #[specta(type = specta_typescript::Number)]
    pub asked_at_utc_ms: i64,
    /// The answer's text. `None` while pending and for [`QuestionAnswerMode::YouDecide`];
    /// the default's text for [`QuestionAnswerMode::Default`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// `None` exactly while pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_mode: Option<QuestionAnswerMode>,
    /// `None` exactly while pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<QuestionAnsweredBy>,
    /// Why this answer: the answering agent's reason ([`QuestionAnsweredBy::Orchestrator`],
    /// never empty) or why nobody answered ([`QuestionAnsweredBy::DefaultFallback`]). `None`
    /// while pending and for the person's own answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_reason: Option<String>,
    /// The agent, CLI and model that answered: set exactly for
    /// [`QuestionAnsweredBy::Orchestrator`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<AgentAttribution>,
    /// When it was answered, in milliseconds since the Unix epoch (UTC). `None` while pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub answered_at_utc_ms: Option<i64>,
    /// `Some(true)`: the person answered this question of a turn and asked to be asked more,
    /// so its node may make one more asking for that turn. Never set on a card's question (a
    /// card's node may ask up to [`QUESTION_ROUNDS_MAX`] times without it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask_more: Option<bool>,
}

/// One question of an `ask_user` call, as the agent writes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AskUserQuestionInput {
    /// The question ([`UserQuestion::prompt_text`]). Not empty, at most
    /// [`QUESTION_TEXT_MAX_CHARS`].
    pub question: String,
    /// Why the agent needs to know ([`UserQuestion::rationale`]). Not empty.
    pub why: String,
    /// The answers to pick from; left out or empty for a free answer.
    #[serde(default)]
    pub choices: Vec<String>,
    /// What the agent takes if nobody answers. Not empty; one of `choices` when there are any.
    pub default_answer: String,
}

/// The arguments of the `ask_user` app tool: every question of one asking, in one call.
///
/// The daemon answers at once and the call never waits for the person: with
/// `AgentToolResult::Accepted` when at least one question is new (its note tells the agent to
/// stop and what was already answered), else with `AgentToolResult::Refused` naming why (too
/// many questions, a question with one choice or more than [`QUESTION_CHOICES_MAX`], the
/// asking past [`QUESTION_ROUNDS_MAX`], a second call in one run, only questions already
/// asked, a secret). A refused call records nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AskUserToolInput {
    /// One to `max_questions_per_asking` questions (default [`QUESTIONS_PER_ASKING_DEFAULT`]).
    pub questions: Vec<AskUserQuestionInput>,
}

/// One decision an agent made itself and handed in with its output (`decisions` of
/// `submit_output`), as a session lists it. Read from the invocations of the session
/// (`invocations.output_json`); never stored on its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AgentDecisionRecord {
    pub session_id: SessionId,
    pub turn_id: TurnId,
    /// The card the deciding run worked on; `None` for a run on the step as a whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    pub node_id: NodeId,
    /// The CLI run that decided (`invocations.id`).
    pub invocation_id: String,
    /// What was decided, as the agent wrote it.
    pub summary: String,
    /// Why, as the agent wrote it. `None`: it gave no reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
    /// When the deciding run ended, in milliseconds since the Unix epoch (UTC).
    #[specta(type = specta_typescript::Number)]
    pub decided_at_utc_ms: i64,
}

/// Answer of `GET /api/sessions/{id}/questions` (every question of the session) and of
/// `GET /api/sessions/{id}/cards/{card_id}/questions` (those of one card): pending and
/// answered, oldest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionQuestionsResponse {
    pub questions: Vec<UserQuestion>,
}

/// Answer of `GET /api/sessions/{id}/decisions`: what the session's agents decided themselves,
/// oldest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionDecisionsResponse {
    pub decisions: Vec<AgentDecisionRecord>,
}

/// The person's answer to one question.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct QuestionAnswerInput {
    pub question_id: QuestionId,
    pub mode: QuestionAnswerMode,
    /// Needed for [`QuestionAnswerMode::Choice`] (one of the question's choices, word for
    /// word) and [`QuestionAnswerMode::FreeText`] (not empty, at most
    /// [`QUESTION_TEXT_MAX_CHARS`]); refused with the other two modes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
}

/// Body of `POST /api/sessions/{id}/questions/answer` (any pending question of the session)
/// and of `POST /api/sessions/{id}/cards/{card_id}/questions/answer` (only that card's).
///
/// All of it is written or none: an unknown question answers 404, one already answered 409,
/// an answer that breaks its mode 400, a secret 422. Some questions of an asking may be left
/// pending; its node runs again once none is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AnswerQuestionsRequest {
    #[serde(default)]
    pub answers: Vec<QuestionAnswerInput>,
    /// `Some(true)`: every other pending question the route covers is answered
    /// [`QuestionAnswerMode::YouDecide`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub you_decide_rest: Option<bool>,
    /// `Some(true)`: the nodes of the turn questions answered here may ask once more
    /// ([`UserQuestion::ask_more`]). Refused (400) on the card route.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask_more: Option<bool>,
}

/// Answer of the two answer routes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AnswerQuestionsResponse {
    /// The questions this request answered, as stored.
    pub answered: Vec<UserQuestion>,
    /// How many questions of the session are still pending after it.
    pub pending: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_runtime::{SessionCommand, SessionEvent};
    use crate::{FlowConfigFile, FlowGraphUiMeta, FlowTurnDef};
    use serde_json::{Value, json};
    use std::num::NonZeroU32;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A stored question on the wire: pending, or answered by `by`.
    fn stored(by: Option<&str>) -> Value {
        let mut raw = json!({
            "id": "qst_1", "session_id": "ses_1", "turn_id": "trn_1", "node_id": "node_dev",
            "invocation_id": "inv_1", "round_number": 1, "dedup_key": "ab12",
            "prompt_text": "Which database?", "rationale": "The schema depends on it.",
            "choices": ["SQLite", "Postgres"], "default_answer": "SQLite", "asked_at_utc_ms": 1
        });
        if let Some(by) = by {
            raw["card_id"] = json!("crd_1");
            raw["answer"] = json!("SQLite");
            raw["answer_mode"] = json!("choice");
            raw["answered_by"] = json!(by);
            raw["answered_at_utc_ms"] = json!(2);
        }
        if by == Some("orchestrator") {
            raw["answer_reason"] = json!("The request asks for one file.");
            raw["attribution"] = json!({
                "agent_id": "agt_1", "agent_name": "Lead", "harness_id": "fake",
                "harness_display_name": "Fake"
            });
        }
        raw
    }

    /// Acceptance 1: the policy's wire names, and `question_policy` (with the flow's cap) on
    /// the flow file, the graph and the step: a definition written before them loads and is
    /// written back without them, and one that sets them keeps them.
    #[test]
    fn question_policy_is_optional_on_flow_file_graph_and_step() -> TestResult {
        for (policy, wire, offers) in [
            (QuestionAskingPolicy::Never, "never", false),
            (QuestionAskingPolicy::WhenUnclear, "when_unclear", true),
            (QuestionAskingPolicy::Always, "always", true),
        ] {
            assert_eq!(serde_json::to_value(policy)?, wire);
            assert_eq!(policy.offers_ask_user(), offers);
        }
        assert_eq!(QuestionAskingPolicy::default(), QuestionAskingPolicy::Never);

        let node =
            |id: &str| json!({ "node_id": id, "label": id, "position": { "x": 0.0, "y": 0.0 } });
        let file = json!({
            "schema_version": 1, "flow_id": "flow_1", "name": "Flow", "description": "",
            "is_template": false, "engine_class": "TurnRoundFlowEngine",
            "start_node": node("start"), "end_node": node("end"),
            "turns": [], "inputs": [], "agents": [], "loops": [], "connections": []
        });
        let meta = json!({ "turns": [], "is_template": false });
        let step = json!({ "id": "spec", "order_index": 0, "title": "Spec", "description": "" });
        let written = |raw: Value, kind: u8| -> Result<Value, serde_json::Error> {
            match kind {
                0 => serde_json::to_value(serde_json::from_value::<FlowConfigFile>(raw)?),
                1 => serde_json::to_value(serde_json::from_value::<FlowGraphUiMeta>(raw)?),
                _ => serde_json::to_value(serde_json::from_value::<FlowTurnDef>(raw)?),
            }
        };
        for (kind, old) in [(0, file), (1, meta.clone()), (2, step)] {
            let back = written(old.clone(), kind)?;
            assert_eq!(back.get("question_policy"), None, "{kind}");
            assert_eq!(back.get("max_questions_per_asking"), None, "{kind}");
            let mut set = old;
            set["question_policy"] = json!("when_unclear");
            set["max_questions_per_asking"] = json!(3);
            let back = written(set, kind)?;
            assert_eq!(back["question_policy"], "when_unclear", "{kind}");
            // The cap is the flow's: a step has none.
            let cap = (kind != 2).then(|| json!(3));
            assert_eq!(back.get("max_questions_per_asking"), cap.as_ref(), "{kind}");
        }
        let mut zero = meta;
        zero["max_questions_per_asking"] = json!(3);
        let cap = serde_json::from_value::<FlowGraphUiMeta>(zero.clone())?;
        assert_eq!(cap.max_questions_per_asking, NonZeroU32::new(3));
        zero["max_questions_per_asking"] = json!(0);
        assert!(serde_json::from_value::<FlowGraphUiMeta>(zero).is_err());
        Ok(())
    }

    /// Acceptance 2: a question round-trips pending and answered by each answerer, a pending
    /// one carries no answer field, and modes and answerers are named in snake case.
    #[test]
    fn user_question_round_trips_pending_and_answered() -> TestResult {
        for (by, wire) in [
            (None, None),
            (Some(QuestionAnsweredBy::Human), Some("human")),
            (Some(QuestionAnsweredBy::Orchestrator), Some("orchestrator")),
            (
                Some(QuestionAnsweredBy::DefaultFallback),
                Some("default_fallback"),
            ),
        ] {
            let raw = stored(wire);
            let question: UserQuestion = serde_json::from_value(raw.clone())?;
            assert_eq!(question.answered_by, by);
            let orchestrator = by == Some(QuestionAnsweredBy::Orchestrator);
            assert_eq!(question.attribution.is_some(), orchestrator);
            assert_eq!(serde_json::to_value(&question)?, raw);
        }
        for (mode, wire) in [
            (QuestionAnswerMode::Choice, "choice"),
            (QuestionAnswerMode::FreeText, "free_text"),
            (QuestionAnswerMode::Default, "default"),
            (QuestionAnswerMode::YouDecide, "you_decide"),
        ] {
            assert_eq!(serde_json::to_value(mode)?, wire);
        }
        Ok(())
    }

    /// Acceptance 3: the tool arguments, the decision record, the answer body, the two question
    /// events (one written before they carried the record reads and is written back as it was)
    /// and the four session commands keep their wire shape and are exported to TypeScript.
    #[test]
    fn question_tool_events_and_commands_keep_their_wire_shape() -> TestResult {
        let input: AskUserToolInput = serde_json::from_value(json!({ "questions": [
            { "question": "Which database?", "why": "Schema.", "default_answer": "SQLite" }
        ] }))?;
        assert!(input.questions.iter().all(|q| q.choices.is_empty()));

        let request: AnswerQuestionsRequest = serde_json::from_value(json!({}))?;
        assert_eq!(serde_json::to_value(&request)?, json!({ "answers": [] }));
        let answer = json!({ "question_id": "qst_1", "mode": "you_decide" });
        let parsed: QuestionAnswerInput = serde_json::from_value(answer.clone())?;
        assert_eq!(serde_json::to_value(&parsed)?, answer);

        let decision = json!({
            "session_id": "ses_1", "turn_id": "trn_1", "node_id": "node_dev",
            "invocation_id": "inv_1", "summary": "Used SQLite", "decided_at_utc_ms": 5
        });
        let parsed: AgentDecisionRecord = serde_json::from_value(decision.clone())?;
        assert_eq!(serde_json::to_value(&parsed)?, decision);

        for (mut event, by) in [
            (
                json!({ "type": "question_asked", "question_id": "qst_1",
                    "from": { "kind": "agent", "agent_id": "agt_dev" }, "to": { "kind": "user" },
                    "text": "Which database?", "choices": ["SQLite", "Postgres"] }),
                None,
            ),
            (
                json!({ "type": "question_answered", "question_id": "qst_1",
                    "by": { "kind": "user" }, "text": "SQLite" }),
                Some("human"),
            ),
        ] {
            let old: SessionEvent = serde_json::from_value(event.clone())?;
            assert_eq!(serde_json::to_value(&old)?, event);
            event["question"] = stored(by);
            let new: SessionEvent = serde_json::from_value(event.clone())?;
            assert_eq!(serde_json::to_value(&new)?, event);
        }

        for command in [
            json!({ "type": "hold_for_questions", "turn_id": "trn_1", "card_id": "crd_1",
                "node_id": "node_dev", "question_ids": ["qst_1"] }),
            json!({ "type": "open_answer_gate", "turn_id": "trn_1", "question_ids": ["qst_1"] }),
            json!({ "type": "dispatch_auto_answer", "invocation_id": "inv_1",
                "question_ids": ["qst_1"] }),
            json!({ "type": "resume_after_questions", "turn_id": "trn_1", "node_id": "node_dev" }),
        ] {
            let parsed: SessionCommand = serde_json::from_value(command.clone())?;
            assert_eq!(serde_json::to_value(&parsed)?, command);
        }

        let ts = crate::export::render_typescript()?;
        let names = "QuestionAskingPolicy QuestionAnswerMode QuestionAnsweredBy UserQuestion \
            AskUserQuestionInput AskUserToolInput AgentDecisionRecord SessionQuestionsResponse \
            SessionDecisionsResponse QuestionAnswerInput AnswerQuestionsRequest \
            AnswerQuestionsResponse";
        for name in names.split(' ') {
            assert!(ts.contains(&format!("export type {name} =")), "{name}");
        }
        let commands =
            "hold_for_questions open_answer_gate dispatch_auto_answer resume_after_questions";
        for wire in commands.split(' ') {
            assert!(ts.contains(&format!("type: \"{wire}\"")), "{wire}");
        }
        Ok(())
    }
}
